use anyhow::Result;
use traz_core::Event;

/// Maximum length, in bytes, of short text fields (`tool`, `type`, `title`,
/// `agent_id`, `branch_name`, file paths). Public so callers can reject
/// oversized input before building an event.
pub const MAX_FIELD_LEN: usize = 500;
pub(crate) const MAX_SUMMARY_LEN: usize = 10_000;
pub(crate) const MAX_FILES_COUNT: usize = 100;
pub(crate) const MAX_TAGS_COUNT: usize = 100;
pub(crate) const MAX_RESULTS: u32 = 1000;

pub(crate) fn validate_field(name: &str, value: &str, max_len: usize) -> Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{} must not be empty", name);
    anyhow::ensure!(
        value.len() <= max_len,
        "{} exceeds maximum length of {} bytes",
        name,
        max_len
    );
    Ok(())
}

/// What a restore did with a table whose rows it does not replace as a whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Merged {
    /// Rows added, or replaced with a later version.
    pub restored: u64,
    /// Those that needed a new number, because another row has theirs.
    pub renumbered: u64,
}

/// Copy the rows of `table` that are missing here from the attached database
/// `source`, if `condition` holds for them (`s` is the row). `columns` are the
/// (quoted) columns that both have. Returns how many kept their number, and how
/// many got a new one because another row here has it.
pub(crate) async fn add_missing_rows(
    tx: &libsql::Transaction,
    source: &str,
    table: &str,
    columns: &[String],
    condition: &str,
) -> Result<(u64, u64)> {
    let columns: Vec<&str> = columns
        .iter()
        .map(String::as_str)
        .filter(|column| *column != "\"id\"")
        .collect();
    let columns = columns.join(", ");
    let missing = format!(
        "FROM {source}.{table} AS s
         WHERE s.uuid NOT IN (SELECT uuid FROM main.{table}) AND ({condition})"
    );
    let added = format!(
        "INSERT INTO main.{table} (id, {columns})
         SELECT id, {columns} {missing} AND s.id NOT IN (SELECT id FROM main.{table})"
    );
    let added = tx.execute(&added, ()).await?;
    let renumbered =
        format!("INSERT INTO main.{table} ({columns}) SELECT {columns} {missing} ORDER BY s.id");
    let renumbered = tx.execute(&renumbered, ()).await?;
    Ok((added, renumbered))
}

pub(crate) async fn collect_events(mut rows: libsql::Rows) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    while let Some(row) = rows.next().await? {
        events.push(row_to_event(&row)?);
    }
    Ok(events)
}

/// An event read from the database, made safe to show: events stored
/// before redaction existed are redacted as they are read.
pub(crate) fn row_to_event(row: &libsql::Row) -> Result<Event> {
    let mut event = raw_row_to_event(row)?;
    traz_core::redact::sanitize_event(&mut event);
    Ok(event)
}

/// When an event happened. Text that is no time counts as now.
pub(crate) fn read_time(text: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now())
}

fn raw_row_to_event(row: &libsql::Row) -> Result<Event> {
    let id: Option<i64> = row.get(0)?;
    let uuid: String = row.get::<Option<String>>(1)?.unwrap_or_default();
    let tool: String = row.get(2)?;
    let event_type: String = row.get(3)?;
    let title: String = row.get(4)?;
    let summary: Option<String> = row.get(5)?;

    let files_str: Option<String> = row.get(6)?;
    let files: Option<Vec<String>> = files_str.map(|s| serde_json::from_str(&s)).transpose()?;

    let metadata_str: Option<String> = row.get(7)?;
    let metadata: Option<serde_json::Value> =
        metadata_str.map(|s| serde_json::from_str(&s)).transpose()?;

    let tags_str: Option<String> = row.get(8)?;
    let tags: Option<Vec<String>> = tags_str.map(|s| serde_json::from_str(&s)).transpose()?;

    let session_id: Option<String> = row.get(9)?;
    let diff: Option<String> = row.get(10)?;
    let branch_name: Option<String> = row.get(11)?;
    let parent_event_id = row.get::<libsql::Value>(12).ok().and_then(|v| match v {
        libsql::Value::Integer(i) => Some(i),
        libsql::Value::Text(t) => t.parse::<i64>().ok(),
        _ => None,
    });

    let is_checkpoint = row.get::<libsql::Value>(13).ok().and_then(|v| match v {
        libsql::Value::Integer(i) => Some(i != 0),
        libsql::Value::Text(t) => Some(t == "1" || t.to_lowercase() == "true"),
        _ => None,
    });

    let agent_id: Option<String> = row.get(14)?;

    let timestamp = read_time(&row.get::<String>(15)?);

    let created_at_str: Option<String> = row.get(16)?;
    let created_at = created_at_str.and_then(|s| {
        chrono::DateTime::parse_from_rfc3339(&s)
            .map(|dt| dt.with_timezone(&chrono::Utc))
            .ok()
    });
    let supersedes: Option<String> = row.get(17)?;

    Ok(Event {
        id,
        uuid,
        tool,
        event_type,
        title,
        summary,
        files,
        metadata,
        tags,
        session_id,
        diff,
        branch_name,
        parent_event_id,
        is_checkpoint,
        agent_id,
        timestamp,
        created_at,
        supersedes,
    })
}
