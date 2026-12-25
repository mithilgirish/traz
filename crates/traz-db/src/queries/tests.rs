#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use crate::database::Db;
    use std::path::PathBuf;
    use std::sync::Arc;
    use traz_core::Event;

    async fn test_db_with_embeddings(embeddings_enabled: bool) -> Db {
        if embeddings_enabled {
            // `Db::catch_up` does not download it.
            traz_embeddings::get_embedder().unwrap();
        }
        let db_builder = libsql::Builder::new_local(":memory:")
            .build()
            .await
            .unwrap();
        let conn = db_builder.connect().unwrap();
        let db = Db {
            conn,
            path: PathBuf::from(":memory:"),
            config: traz_core::TrazConfig {
                db_path: PathBuf::from(":memory:"),
                api_port: 4000,
                embeddings_enabled,
                embeddings_model_path: None,
                backup_keep: traz_core::config::DEFAULT_BACKUP_KEEP,
                confirm_above: traz_core::config::DEFAULT_CONFIRM_ABOVE,
                safety_copies: 0,
                save_prompts: None,
                secret_patterns: Vec::new(),
                git_hooks: true,
                live_agents: true,
                main_branch: None,
                cuby_name: None,
                cuby_color: None,
                safety_dir: None,
                live_db: None,
                shared_dir: None,
            },
            write_lock: tokio::sync::Mutex::new(()),
            pending_backup: std::sync::Mutex::new(None),
        };
        db.migrate().await.unwrap();
        db
    }

    /// Secrets never reach the database, and a secret already in an
    /// older row is redacted when it is read.
    #[tokio::test]
    async fn test_secrets_are_redacted_on_write_and_on_read() {
        let db = test_db().await;
        let secret = "gh\
                p_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789";
        let event = Event::new(
            "claude-code".into(),
            "task".into(),
            "Rotate the deploy token\x1b]52;c;cHduZWQ=\x07".into(),
            Some(format!("Set GITHUB_TOKEN to {secret}")),
            None,
            None,
        )
        .with_diff("diff --git a/.env b/.env\n+GITHUB_TOKEN=abcdef123456\n".into())
        .with_metadata(serde_json::json!({ "prompt": format!("here is my key {secret}") }));
        let id = db.insert_event(&event).await.unwrap();

        let mut rows = db
            .conn
            .query(
                "SELECT title, summary, diff, metadata FROM events WHERE id = ?1",
                [id],
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        let stored: Vec<String> = (0..4).map(|i| row.get::<String>(i).unwrap()).collect();
        for column in &stored {
            assert!(!column.contains(secret), "secret stored: {column}");
            assert!(
                !column.contains("abcdef123456"),
                "secrets file stored: {column}"
            );
            assert!(!column.contains('\x1b'), "escape stored: {column}");
        }
        assert!(stored[1].contains(traz_core::redact::REDACTED));

        // A row written before redaction existed.
        db.conn
            .execute(
                "UPDATE events SET summary = ?1 WHERE id = ?2",
                libsql::params![format!("old note with {secret}"), id],
            )
            .await
            .unwrap();
        let read = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(
            read.summary.as_deref(),
            Some(&*format!("old note with {}", traz_core::redact::REDACTED))
        );
    }

    async fn test_db() -> Db {
        test_db_with_embeddings(false).await
    }

    /// An event on `branch`, which replaces the event `older`.
    async fn put_on(db: &Db, branch: &str, title: &str, older: Option<i64>) -> i64 {
        let mut event = sample_event("cursor", "decision", title).with_branch(Some(branch.into()));
        if let Some(id) = older {
            event = event.with_superseded(&db.event_to_supersede(id).await.unwrap());
        }
        db.insert_event(&event).await.unwrap()
    }

    #[tokio::test]
    async fn the_latest_checkpoint_is_found_behind_newer_events() {
        let db = test_db().await;
        assert!(db.latest_checkpoint(None).await.unwrap().is_none());
        let stop = async |branch: &str, agent: Option<&str>| {
            let mut event = sample_event("cursor", "checkpoint", "Stop")
                .with_branch(Some(branch.into()))
                .with_checkpoint(true);
            event.agent_id = agent.map(str::to_owned);
            db.insert_event(&event).await.unwrap()
        };
        stop("main", None).await;
        let on_main = stop("main", None).await;
        for _ in 0..150 {
            put_on(&db, "main", "Work", None).await;
        }
        let on_cart = stop("cart", None).await;
        stop("main", Some("planner")).await;

        let latest = async |branches: Option<&[String]>| {
            let found = db.latest_checkpoint(branches).await.unwrap();
            found.map(|(event, newer)| (event.id.unwrap(), newer))
        };
        assert_eq!(latest(None).await, Some((on_cart, 1)));
        let main = Some((on_main, 152));
        assert_eq!(latest(Some(&["main".to_owned()])).await, main);
        assert_eq!(latest(Some(&["other".to_owned()])).await, None);
    }

    #[tokio::test]
    async fn the_latest_work_is_what_was_saved_and_not_what_git_did() {
        let db = test_db().await;
        let save = async |event_type: &str| {
            let event = sample_event("cursor", event_type, event_type);
            db.insert_event(&event).await.unwrap()
        };
        let latest = async || {
            let (events, commits) = db.latest_work(2).await.unwrap();
            let ids: Vec<_> = events.iter().filter_map(|event| event.id).collect();
            (ids, commits)
        };
        assert_eq!(latest().await, (vec![], 0));
        save("branch_switch").await;
        let commit = save("commit").await;
        assert_eq!(latest().await, (vec![commit], 0), "better than nothing");

        save("decision").await;
        let (fix, feature) = (save("bug_fix").await, save("feature").await);
        for event_type in ["commit", "pre_push", "commit"] {
            save(event_type).await;
        }
        let stop = sample_event("cursor", "checkpoint", "Stop").with_checkpoint(true);
        db.insert_event(&stop).await.unwrap();
        assert_eq!(latest().await, (vec![feature, fix], 2));
    }

    #[tokio::test]
    async fn turns_do_not_push_everything_else_out_of_the_latest_work() {
        let db = test_db().await;
        let save = async |event_type: &str| {
            let event = sample_event("claude-code", event_type, event_type);
            db.insert_event(&event).await.unwrap()
        };
        let latest = async || {
            let (events, _) = db.latest_work(4).await.unwrap();
            let ids = events.iter().filter_map(|event| event.id);
            ids.collect::<Vec<_>>()
        };
        for _ in 1..=6 {
            save("task").await;
        }
        assert_eq!(latest().await, [6, 5, 4, 3], "there is nothing else");
        save("decision").await;
        assert_eq!(latest().await, [7, 6, 5, 4]);
        for _ in 8..=9 {
            save("feature").await;
        }
        for _ in 10..=13 {
            save("task").await;
        }
        assert_eq!(latest().await, [13, 12, 9, 8]);
        for _ in 14..=17 {
            save("feature").await;
        }
        assert_eq!(latest().await, [17, 16, 15, 14], "older turns are no news");
    }

    #[tokio::test]
    async fn a_new_branch_has_the_memory_of_the_main_one() {
        for (named, main) in [
            (None, "main"),
            (None, "master"),
            (Some("trunk"), "trunk"),
            // One that is not used is not the main one, whatever is said.
            (Some("trunk"), "main"),
        ] {
            let mut db = test_db().await;
            db.config.main_branch = named.map(str::to_owned);
            let latest = put_on(&db, main, "Use libSQL", None).await;
            put_on(&db, "other", "Try Redis", None).await;
            let id = put_on(&db, "feature", "Add login", None).await;
            let event = db.get_event(id).await.unwrap().unwrap();
            assert_eq!(event.parent_event_id, Some(latest), "{main}");
            let branches = db.get_ancestor_branches("feature").await.unwrap();
            assert_eq!(branches, ["feature", main]);
        }

        // It comes first where an older one is still there.
        let mut db = test_db().await;
        db.config.main_branch = Some("trunk".into());
        let trunk = put_on(&db, "trunk", "Use libSQL", None).await;
        put_on(&db, "master", "Moved to trunk", None).await;
        let id = put_on(&db, "feature", "Add login", None).await;
        let event = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(event.parent_event_id, Some(trunk));

        // Where `main` holds the releases, it does not have what is only on the
        // branch that others start from.
        let mut db = test_db().await;
        db.config.main_branch = Some("develop".into());
        put_on(&db, "main", "Release 1", None).await;
        put_on(&db, "develop", "Use libSQL", None).await;
        let branches = db.get_ancestor_branches("main").await.unwrap();
        assert_eq!(branches, ["main"]);
        let branches = db.get_ancestor_branches("develop").await.unwrap();
        assert_eq!(branches, ["develop", "main"]);

        // Without a word, no other name counts as the main one.
        let db = test_db().await;
        put_on(&db, "trunk", "Use libSQL", None).await;
        put_on(&db, "feature", "Add login", None).await;
        let branches = db.get_ancestor_branches("feature").await.unwrap();
        assert_eq!(branches, ["feature"]);
    }

    /// `parent_event_id` is the order of events, and says which branches belong
    /// together. If it held the replaced event, `main` would show the memory of
    /// a branch that was never merged.
    #[tokio::test]
    async fn replacing_an_event_leaves_the_order_of_events_alone() {
        let db = test_db().await;
        let idea = put_on(&db, "idea", "Use Redis", None).await;
        let latest = put_on(&db, "main", "Add login", None).await;
        let id = put_on(&db, "main", "Use libSQL", Some(idea)).await;

        let new = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(new.parent_event_id, Some(latest));
        assert_eq!(db.get_ancestor_branches("main").await.unwrap(), ["main"]);

        let (older, newer) = db.superseded(&new).await.unwrap();
        assert_eq!(older.unwrap().id, Some(idea));
        assert!(newer.is_empty());
    }

    #[tokio::test]
    async fn an_event_knows_what_replaced_it_until_that_is_deleted() {
        let db = test_db().await;
        let old = put_on(&db, "main", "Use SQLite", None).await;
        let first = put_on(&db, "main", "Use Redis", Some(old)).await;
        let second = put_on(&db, "main", "Use libSQL", Some(old)).await;
        let newer = |id: i64| {
            let db = &db;
            async move {
                let event = db.get_event(id).await.unwrap().unwrap();
                let (_, newer) = db.superseded(&event).await.unwrap();
                newer.into_iter().filter_map(|e| e.id).collect::<Vec<_>>()
            }
        };
        assert_eq!(newer(old).await, [first, second]);
        assert!(newer(first).await.is_empty());

        db.delete_event(first).await.unwrap();
        assert_eq!(newer(old).await, [second]);

        // The new one still says that it replaced something.
        db.delete_event(old).await.unwrap();
        let event = db.get_event(second).await.unwrap().unwrap();
        assert!(event.supersedes.is_some());
        assert!(db.superseded(&event).await.unwrap().0.is_none());

        let error = db.event_to_supersede(old).await.unwrap_err().to_string();
        assert!(error.contains(&format!("#{old} not found")), "{error}");
    }

    #[tokio::test]
    async fn a_tag_is_found_with_and_without_its_sign() {
        let db = test_db().await;
        for (title, tag) in [("one", "auth"), ("two", "#auth"), ("three", "authors")] {
            let event = sample_event("cursor", "note", title).with_tags(vec![tag.into()]);
            db.insert_event(&event).await.unwrap();
        }
        for tag in ["auth", "#auth", " #auth "] {
            let filters = crate::SearchFilters {
                tag: Some(tag),
                ..Default::default()
            };
            let found = db.search_events("Summary", &filters, 10).await.unwrap();
            let mut titles: Vec<_> = found.iter().map(|e| e.title.as_str()).collect();
            titles.sort_unstable();
            assert_eq!(titles, ["one", "two"], "{tag:?}");
        }
    }

    #[tokio::test]
    async fn labels_have_a_limit() {
        let db = test_db().await;
        let event = || sample_event("cursor", "note", "labels");
        let long = "x".repeat(501);
        for (event, problem) in [
            (event().with_tags(vec![long.clone()]), "tag exceeds"),
            (event().with_tags(vec!["a".into(); 101]), "Too many tags"),
            (event().with_session(long), "session_id exceeds"),
        ] {
            let error = db.insert_event(&event).await.unwrap_err().to_string();
            assert!(error.contains(problem), "{error}");
        }
        // As the hooks save it for a tool that sends no session.
        db.insert_event(&event().with_session(String::new()))
            .await
            .unwrap();
    }

    fn sample_event(tool: &str, event_type: &str, title: &str) -> Event {
        Event::new(
            tool.to_string(),
            event_type.to_string(),
            title.to_string(),
            Some(format!("Summary for {}", title)),
            Some(vec!["src/main.rs".to_string()]),
            None,
        )
    }

    #[tokio::test]
    async fn test_insert_and_retrieve() {
        let db = test_db().await;
        let event = sample_event("cursor", "feature", "Added login page");
        let id = db.insert_event(&event).await.unwrap();
        assert!(id > 0);

        let retrieved = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(retrieved.title, "Added login page");
        assert_eq!(retrieved.tool, "cursor");
        assert_eq!(retrieved.event_type, "feature");
        assert!(retrieved.summary.is_some());
        assert!(retrieved.files.is_some());
    }

    #[tokio::test]
    async fn test_delete_event() {
        let db = test_db().await;
        let event = sample_event("aider", "bug_fix", "Fix null pointer");
        let id = db.insert_event(&event).await.unwrap();

        assert!(db.delete_event(id).await.unwrap());
        assert!(!db.delete_event(id).await.unwrap()); // already deleted
        assert!(db.get_event(id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_search() {
        let db = test_db().await;
        let e1 = Event::new("t1".into(), "f1".into(), "Find me".into(), None, None, None);
        let e2 = Event::new("t2".into(), "f2".into(), "Hide me".into(), None, None, None);
        let e3 = Event::new(
            "t3".into(),
            "f3".into(),
            "Auth issue".into(),
            Some("bug".into()),
            None,
            None,
        );

        db.insert_event(&e1).await.unwrap();
        db.insert_event(&e2).await.unwrap();
        db.insert_event(&e3).await.unwrap();

        let results = db
            .search_events("Find", &crate::queries::read::SearchFilters::default(), 10)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Find me");

        // Test multi-word search: 'Auth' in title and 'bug' in summary
        let results2 = db
            .search_events(
                "Auth bug",
                &crate::queries::read::SearchFilters::default(),
                10,
            )
            .await
            .unwrap();
        assert_eq!(results2.len(), 1);
        assert_eq!(results2[0].title, "Auth issue");
    }

    #[tokio::test]
    async fn what_has_no_letter_or_number_is_no_word_to_search_for() {
        let db = test_db().await;
        for title in ["Login bug: the cookie stays", "Dark mode"] {
            let event = Event::new("cli".into(), "note".into(), title.into(), None, None, None);
            db.insert_event(&event).await.unwrap();
        }
        let filters = crate::queries::read::SearchFilters::default();
        let search = async |query: &str| -> Vec<String> {
            let found = db.search_events(query, &filters, 10).await.unwrap();
            found.into_iter().map(|event| event.title).collect()
        };
        for query in [
            "login - bug",
            "login / bug",
            "- login -- bug .",
            "login_ bug",
        ] {
            assert_eq!(
                search(query).await,
                ["Login bug: the cookie stays"],
                "{query}"
            );
        }
        assert!(search("login - mode").await.is_empty());
        // Without a word everything is listed, whatever else is typed.
        for query in ["", " ", "!!!", "-", "--", "_ /"] {
            assert_eq!(search(query).await.len(), 2, "{query:?}");
        }
        for question in ["-", "why - / ?"] {
            assert!(db.ask(question, 8).await.unwrap().is_empty(), "{question}");
        }
        let found = db.ask("Why the login - and the cookie?", 8).await.unwrap();
        assert_eq!(found[0].title, "Login bug: the cookie stays");
    }

    #[tokio::test]
    async fn test_search_with_tool_filter() {
        let db = test_db().await;
        db.insert_event(&sample_event("cursor", "feature", "Auth module"))
            .await
            .unwrap();
        db.insert_event(&sample_event("claude", "feature", "Auth refactor"))
            .await
            .unwrap();

        let results = db
            .search_events(
                "Auth",
                &crate::queries::read::SearchFilters {
                    tools: vec!["cursor"],
                    ..Default::default()
                },
                10,
            )
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].tool, "cursor");
    }

    /// The filters and the limit are numbered parameters of one statement.
    #[tokio::test]
    async fn search_filters_take_several_names_each() {
        let db = test_db().await;
        for (tool, kind, branch) in [
            ("cursor", "bug_fix", "main"),
            ("cursor", "bugfix", "dev"),
            ("claude", "bugfix", "main"),
            ("claude", "bugfix", "old"),
            ("cursor", "feature", "main"),
            ("git", "bug_fix", "main"),
        ] {
            let title = format!("Auth {tool} {kind} {branch}");
            let event = sample_event(tool, kind, &title).with_branch(Some(branch.to_owned()));
            db.insert_event(&event).await.unwrap();
        }
        let filters = crate::queries::read::SearchFilters {
            tools: vec!["cursor", "claude"],
            event_types: vec!["bugfix", "bug_fix"],
            since: Some(chrono::Utc::now() - chrono::Duration::days(1)),
            branch_names: Some(vec!["main", "dev"]),
            ..Default::default()
        };
        // Without words to search for, the newest events that pass the filters.
        for query in ["auth", ""] {
            let found = db.search_events(query, &filters, 10).await.unwrap();
            let mut titles: Vec<_> = found.iter().map(|e| e.title.as_str()).collect();
            titles.sort_unstable();
            let expected = [
                "Auth claude bugfix main",
                "Auth cursor bug_fix main",
                "Auth cursor bugfix dev",
            ];
            assert_eq!(titles, expected, "{query:?}");
            let found = db.search_events(query, &filters, 2).await.unwrap();
            assert_eq!(found.len(), 2, "{query:?}");
        }
    }

    #[tokio::test]
    async fn test_timeline_order() {
        let db = test_db().await;
        db.insert_event(&sample_event("t1", "f", "First"))
            .await
            .unwrap();
        db.insert_event(&sample_event("t2", "f", "Second"))
            .await
            .unwrap();
        db.insert_event(&sample_event("t3", "f", "Third"))
            .await
            .unwrap();

        let timeline = db.get_timeline(10).await.unwrap();
        assert_eq!(timeline.len(), 3);
        // Timeline is oldest-first
        assert_eq!(timeline[0].title, "First");
        assert_eq!(timeline[2].title, "Third");
    }

    #[tokio::test]
    async fn test_recent_events_order() {
        let db = test_db().await;
        db.insert_event(&sample_event("t1", "f", "First"))
            .await
            .unwrap();
        db.insert_event(&sample_event("t2", "f", "Second"))
            .await
            .unwrap();

        let recent = db.get_recent_events(10).await.unwrap();
        // Recent is newest-first
        assert_eq!(recent[0].title, "Second");
        assert_eq!(recent[1].title, "First");
    }

    #[tokio::test]
    async fn test_stats() {
        let db = test_db().await;
        db.insert_event(&sample_event("cursor", "feature", "A"))
            .await
            .unwrap();
        db.insert_event(&sample_event("cursor", "bug_fix", "B"))
            .await
            .unwrap();
        db.insert_event(&sample_event("claude", "refactor", "C"))
            .await
            .unwrap();

        let stats = db.get_stats().await.unwrap();
        assert!(!stats.is_empty());
        // cursor should have 2, claude should have 1
        let cursor_count = stats.iter().find(|(t, _)| t == "cursor").map(|(_, c)| *c);
        assert_eq!(cursor_count, Some(2));

        let count = db.count_events().await.unwrap();
        assert_eq!(count, 3);
    }

    #[tokio::test]
    async fn the_memory_of_one_agent_can_be_read_alone() {
        let db = test_db().await;
        let start = chrono::Utc::now() - chrono::Duration::hours(10);
        for (hour, tool, agent, title) in [
            (0, "claude-code", None, "Parser by the main agent"),
            (1, "claude-code", Some("planner"), "Parser by its planner"),
            (
                2,
                "claude-code",
                Some("planner-2"),
                "Parser by its second planner",
            ),
            (3, "cursor", Some("planner"), "Parser by another planner"),
        ] {
            let mut event = sample_event(tool, "feature", title);
            event.agent_id = agent.map(str::to_owned);
            event.timestamp = start + chrono::Duration::hours(hour);
            event.branch_name = Some("main".to_owned());
            db.insert_event(&event).await.unwrap();
        }
        let all = [
            "Parser by another planner",
            "Parser by its second planner",
            "Parser by its planner",
            "Parser by the main agent",
        ];

        for (tools, agents, whose, wanted) in [
            (vec![], vec![], None, all.to_vec()),
            (
                vec![],
                vec!["planner"],
                Some("agent planner"),
                vec![all[0], all[2]],
            ),
            (
                vec!["claude-code"],
                vec!["planner"],
                Some("claude-code/planner"),
                vec![all[2]],
            ),
            (
                vec!["claude-code"],
                vec![],
                Some("claude-code"),
                all[1..].to_vec(),
            ),
            (vec![], vec!["plan"], Some("agent plan"), vec![]),
        ] {
            let filters = crate::SearchFilters {
                tools,
                agents,
                branch_names: Some(vec!["main"]),
                ..Default::default()
            };
            assert_eq!(filters.whose().as_deref(), whose);

            let recent = db.get_filtered_events(10, &filters).await.unwrap();
            let titles: Vec<&str> = recent.iter().map(|event| event.title.as_str()).collect();
            assert_eq!(titles, wanted);

            let found = db.hybrid_search("parser", &filters, 10).await.unwrap();
            assert_eq!(found.len(), wanted.len());
            assert!(
                found
                    .iter()
                    .all(|(event, _)| wanted.contains(&event.title.as_str()))
            );

            for query in [None, Some("parser")] {
                for (format, only) in [
                    (traz_core::OutputFormat::Markdown, "**Only:** "),
                    (traz_core::OutputFormat::Dense, "only|"),
                ] {
                    let context = db
                        .get_context_optimized(query, 10, format, None, false, &filters)
                        .await
                        .unwrap();
                    for title in all {
                        assert_eq!(
                            context.contains(title),
                            wanted.contains(&title),
                            "{context}"
                        );
                    }
                    let only = whose.map(|whose| format!("{only}{whose}\n"));
                    assert!(only.iter().all(|only| context.contains(only)), "{context}");
                    let has_hint = context.contains("Events on other branches are not shown");
                    assert_eq!(has_hint, wanted.is_empty(), "{context}");
                    // Who else is in the memory is clutter then.
                    let has_statistics =
                        context.contains("tools|") || context.contains("## Tools Used");
                    assert_eq!(has_statistics, whose.is_none(), "{context}");
                }
            }
        }

        let agents = |tools: &[&str]| {
            let tools: Vec<String> = tools.iter().map(|tool| tool.to_string()).collect();
            let db = &db;
            async move { db.count_by_agent(&tools).await.unwrap() }
        };
        let named = |name: &str, events: i64| (name.to_owned(), events);
        assert_eq!(
            agents(&[]).await,
            [named("planner", 2), named("planner-2", 1)]
        );
        assert_eq!(agents(&["cursor"]).await, [named("planner", 1)]);
        assert!(agents(&["git"]).await.is_empty());

        let between = crate::SearchFilters {
            since: Some(start + chrono::Duration::minutes(30)),
            until: Some(start + chrono::Duration::minutes(150)),
            ..Default::default()
        };
        assert_eq!(db.get_filtered_events(10, &between).await.unwrap().len(), 2);
        assert_eq!(
            db.hybrid_search("parser", &between, 10)
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_blank_name_filters_nothing() {
        let whose = |tool, agent| crate::SearchFilters::written_by(tool, agent).whose();
        assert_eq!(whose(None, None), None);
        for blank in ["", " ", "\n"] {
            let filters = crate::SearchFilters::written_by(Some(blank), Some(blank));
            assert!(filters.tools.is_empty() && filters.agents.is_empty());
            assert_eq!(whose(Some("cursor"), Some(blank)).unwrap(), "cursor");
            assert_eq!(whose(Some(blank), Some("a")).unwrap(), "agent a");
        }
        assert_eq!(whose(Some("cursor"), Some("a\nb")).unwrap(), "cursor/a b");
        let filters = crate::SearchFilters {
            agents: vec!["planner", " planner "],
            ..Default::default()
        };
        assert_eq!(filters.whose().unwrap(), "agent planner");
    }

    #[tokio::test]
    async fn test_filtered_events() {
        let db = test_db().await;
        db.insert_event(&sample_event("cursor", "feature", "A"))
            .await
            .unwrap();
        db.insert_event(&sample_event("claude", "bug_fix", "B"))
            .await
            .unwrap();
        db.insert_event(&sample_event("cursor", "bug_fix", "C"))
            .await
            .unwrap();

        let filters = |tools: &[&'static str], types: &[&'static str]| crate::SearchFilters {
            tools: tools.to_vec(),
            event_types: types.to_vec(),
            ..Default::default()
        };

        // Filter by tool
        let results = db
            .get_filtered_events(10, &filters(&["cursor"], &[]))
            .await
            .unwrap();
        assert_eq!(results.len(), 2);

        // Filter by type
        let results = db
            .get_filtered_events(10, &filters(&[], &["bug_fix"]))
            .await
            .unwrap();
        assert_eq!(results.len(), 2);

        // Filter by tool AND type
        let results = db
            .get_filtered_events(10, &filters(&["cursor"], &["bug_fix"]))
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "C");
    }

    #[tokio::test]
    async fn test_get_last_event_id() {
        let db = test_db().await;
        assert!(db.get_last_event_id().await.unwrap().is_none());

        db.insert_event(&sample_event("t", "f", "A")).await.unwrap();
        let id2 = db.insert_event(&sample_event("t", "f", "B")).await.unwrap();

        assert_eq!(db.get_last_event_id().await.unwrap(), Some(id2));
    }

    #[tokio::test]
    async fn test_get_event_by_uuid() {
        let db = test_db().await;
        let event = sample_event("cursor", "feature", "UUID test");
        let uuid = event.uuid.clone();
        db.insert_event(&event).await.unwrap();

        let found = db.get_event_by_uuid(&uuid).await.unwrap();
        assert!(found.is_some());
        assert_eq!(found.unwrap().title, "UUID test");

        assert!(db.get_event_by_uuid("nonexistent").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_session_events() {
        let db = test_db().await;
        let e1 = sample_event("t", "f", "A").with_session("sess-1".into());
        let e2 = sample_event("t", "f", "B").with_session("sess-1".into());
        let e3 = sample_event("t", "f", "C").with_session("sess-2".into());

        db.insert_event(&e1).await.unwrap();
        db.insert_event(&e2).await.unwrap();
        db.insert_event(&e3).await.unwrap();

        let sess1 = db.get_session_events("sess-1", 10).await.unwrap();
        assert_eq!(sess1.len(), 2);

        let sessions = db.get_sessions().await.unwrap();
        assert_eq!(sessions.len(), 2);
    }

    #[tokio::test]
    async fn test_context_summary() {
        let db = test_db().await;
        db.insert_event(
            &sample_event("cursor", "feature", "Built auth").with_tags(vec!["security".into()]),
        )
        .await
        .unwrap();
        db.insert_event(&sample_event("claude", "bug_fix", "Fixed race"))
            .await
            .unwrap();

        let ctx = db.get_context_summary(None, 10).await.unwrap();
        assert!(ctx.contains("Engineering Context Summary"));
        assert!(ctx.contains("cursor"));
        assert!(ctx.contains("Built auth"));
        assert!(ctx.contains("Fixed race"));
        assert!(ctx.contains("#security"));
    }

    #[tokio::test]
    #[ignore = "Requires downloading embedding model"]
    async fn test_context_summary_rag() {
        let db = test_db_with_embeddings(true).await;

        db.insert_event(&sample_event(
            "cursor",
            "feature",
            "Built authentication system",
        ))
        .await
        .unwrap();
        db.insert_event(&sample_event(
            "claude",
            "bug_fix",
            "Fixed CSS layout issues",
        ))
        .await
        .unwrap();

        db.catch_up(10).await;
        let ctx = db
            .get_context_summary(Some("auth login"), 10)
            .await
            .unwrap();
        assert!(ctx.contains("Relevant Context (RAG"));
        assert!(ctx.contains("Built authentication system"));
        assert!(!ctx.contains("CSS layout"));
    }

    #[tokio::test]
    async fn test_tags_and_metadata() {
        let db = test_db().await;
        let event = sample_event("t", "f", "Tagged")
            .with_tags(vec!["rust".into(), "perf".into()])
            .with_metadata(serde_json::json!({"key": "value"}));
        let id = db.insert_event(&event).await.unwrap();

        let retrieved = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(retrieved.tags.unwrap(), vec!["rust", "perf"]);
        assert_eq!(retrieved.metadata.unwrap()["key"], "value");
    }

    #[tokio::test]
    async fn test_diff_storage() {
        let db = test_db().await;
        let event =
            sample_event("t", "f", "With diff").with_diff("+added line\n-removed line".into());
        let id = db.insert_event(&event).await.unwrap();

        let retrieved = db.get_event(id).await.unwrap().unwrap();
        assert!(retrieved.diff.unwrap().contains("+added line"));
    }

    #[tokio::test]
    async fn test_validation_rejects_empty_fields() {
        let db = test_db().await;
        let event = Event::new("".into(), "f".into(), "T".into(), None, None, None);
        assert!(db.insert_event(&event).await.is_err());

        let event = Event::new("t".into(), "".into(), "T".into(), None, None, None);
        assert!(db.insert_event(&event).await.is_err());

        let event = Event::new("t".into(), "f".into(), "  ".into(), None, None, None);
        assert!(db.insert_event(&event).await.is_err());
    }

    #[tokio::test]
    async fn test_limit_capping() {
        let db = test_db().await;
        for i in 0..5 {
            db.insert_event(&sample_event("t", "f", &format!("Event {}", i)))
                .await
                .unwrap();
        }

        let events = db.get_recent_events(3).await.unwrap();
        assert_eq!(events.len(), 3);

        let events = db.get_recent_events(100).await.unwrap();
        assert_eq!(events.len(), 5);
    }

    #[tokio::test]
    #[ignore = "Requires downloading embedding model"]
    async fn test_semantic_search() {
        let db = test_db_with_embeddings(true).await;

        let e1 = Event::new(
            "t1".into(),
            "f1".into(),
            "Authentication bug fix in backend".into(),
            Some("Fixed database reconnect during login session".into()),
            None,
            None,
        )
        .with_branch(Some("main".to_string()));
        let e2 = Event::new(
            "t2".into(),
            "f2".into(),
            "Frontend CSS layout redesign".into(),
            Some("Re-aligned flex box grid items to center".into()),
            None,
            None,
        )
        .with_branch(Some("main".to_string()));

        let id1 = db.insert_event(&e1).await.unwrap();
        let id2 = db.insert_event(&e2).await.unwrap();

        db.catch_up(10).await;
        // Search for something related to auth
        let results = db
            .semantic_search(
                "login database",
                &crate::queries::read::SearchFilters {
                    branch_names: Some(vec!["main"]),
                    ..Default::default()
                },
                10,
            )
            .await
            .unwrap();

        // Assert we got results back
        assert!(!results.is_empty());
        // e1 should be ranked first because it contains "login" and "database reconnect"
        assert_eq!(results[0].0.id, Some(id1));

        // Search for something related to styling
        let results_css = db
            .semantic_search(
                "css flexbox layout alignment",
                &crate::queries::read::SearchFilters {
                    branch_names: Some(vec!["main"]),
                    ..Default::default()
                },
                10,
            )
            .await
            .unwrap();
        assert!(!results_css.is_empty());
        assert_eq!(results_css[0].0.id, Some(id2));
    }

    #[tokio::test]
    async fn test_db_concurrency() {
        use std::sync::Arc;

        // Create a real database file in a temp directory so separate connections
        // actually hit the filesystem concurrently
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir = std::env::temp_dir().join(format!("traz_db_concurrency_{}", ts));
        let _ = std::fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");

        // Initialize the DB file by opening it once
        {
            let _db = Db::open(&db_path).await.unwrap();
        }

        // Spawn multiple tasks, each opening their own Connection to the same db_path,
        // and concurrently calling insert_event
        let db_path_arc = Arc::new(db_path.clone());
        let mut handles = vec![];

        for i in 0..10 {
            let path_clone = Arc::clone(&db_path_arc);
            let handle = tokio::spawn(async move {
                let db = Db::open(&path_clone).await.unwrap();
                let event = sample_event("cursor", "feature", &format!("Thread {} event", i));
                db.insert_event(&event).await.unwrap();
            });
            handles.push(handle);
        }

        // Wait for all tasks to finish
        for handle in handles {
            handle.await.unwrap();
        }

        // Verify all 10 events were written successfully
        let db = Db::open(&db_path).await.unwrap();
        let count = db.count_events().await.unwrap();
        assert_eq!(count, 10);

        let _ = std::fs::remove_dir_all(unique_dir);
    }

    #[tokio::test]
    async fn test_db_shared_arc_concurrency() {
        let ts = uuid::Uuid::new_v4().to_string();
        let unique_dir = std::env::temp_dir().join(format!("traz_db_shared_arc_{}", ts));
        std::fs::create_dir_all(&unique_dir).unwrap();
        let db_path = unique_dir.join("traz.db");

        let db = Arc::new(Db::open(&db_path).await.unwrap());
        let mut handles = vec![];

        for i in 0..20 {
            let db_clone = Arc::clone(&db);
            let handle = tokio::spawn(async move {
                let event = sample_event("cursor", "feature", &format!("Thread {} event", i));
                db_clone.insert_event(&event).await.unwrap()
            });
            handles.push(handle);
        }

        let mut ids = std::collections::HashSet::new();
        for handle in handles {
            let id = handle.await.unwrap();
            ids.insert(id);
        }

        // Verify all events were written successfully and got unique IDs
        assert_eq!(ids.len(), 20);
        let count = db.count_events().await.unwrap();
        assert_eq!(count, 20);

        let _ = std::fs::remove_dir_all(unique_dir);
    }

    #[tokio::test]
    async fn test_compress_events() {
        let db = test_db().await;

        // 1. Insert an old event (e.g. 5 days ago)
        let mut old_event = sample_event("cursor", "bug_fix", "Old bug fix");
        let five_days_ago = chrono::Utc::now() - chrono::Duration::days(5);
        old_event.timestamp = five_days_ago;
        let old_id = db.insert_event(&old_event).await.unwrap();

        // 2. Insert a new event (e.g. just now)
        let new_event = sample_event("cursor", "feature", "New feature");
        let new_id = db.insert_event(&new_event).await.unwrap();

        // 3. Compress events older than 3 days
        let outcome = db
            .compress_events(3, "Summary of older epoch")
            .await
            .unwrap();

        assert_eq!(outcome.compressed_events, 1);
        let epoch_id = outcome.epoch_event_id.unwrap();

        // Verify old event was deleted
        assert!(db.get_event(old_id).await.unwrap().is_none());

        // Verify new event still exists
        assert!(db.get_event(new_id).await.unwrap().is_some());

        // Verify epoch event was created
        let epoch_event = db.get_event(epoch_id).await.unwrap().unwrap();
        assert_eq!(epoch_event.event_type, "epoch");
        // The caller's summary, then a digest of what it replaced.
        let summary = epoch_event.summary.unwrap();
        assert!(
            summary.starts_with("Summary of older epoch\n\nCompressed 1 event(s):\n- "),
            "{summary}"
        );
        assert!(
            summary.contains("[bug_fix] Old bug fix (cursor)"),
            "{summary}"
        );
    }

    #[tokio::test]
    async fn test_hybrid_search_without_embeddings() {
        let db = test_db().await;
        // Since test_db has embeddings disabled by default config,
        // hybrid_search should fallback to purely keyword search results
        let _id1 = db
            .insert_event(&sample_event("claude", "decision", "Rust is great"))
            .await
            .unwrap();
        let id2 = db
            .insert_event(&sample_event("claude", "bug_fix", "Fix compilation error"))
            .await
            .unwrap();

        let results = db
            .hybrid_search(
                "compilation",
                &crate::queries::read::SearchFilters::default(),
                10,
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0.id, Some(id2));
    }

    #[tokio::test]
    async fn test_get_context_optimized_budget() {
        let db = test_db().await;
        db.insert_event(&sample_event("cursor", "feature", "Event A"))
            .await
            .unwrap();
        db.insert_event(&sample_event("cursor", "feature", "Event B"))
            .await
            .unwrap();
        db.insert_event(&sample_event("cursor", "feature", "Event C"))
            .await
            .unwrap();

        let everything = crate::SearchFilters::default();

        // 1. Markdown Format - Unlimited budget
        let markdown_ctx = db
            .get_context_optimized(
                None,
                10,
                traz_core::OutputFormat::Markdown,
                None,
                false,
                &everything,
            )
            .await
            .unwrap();
        assert!(markdown_ctx.contains("# traz — Engineering Context Summary"));
        assert!(markdown_ctx.contains("Event A"));
        assert!(markdown_ctx.contains("Event B"));
        assert!(markdown_ctx.contains("Event C"));

        // 2. Dense Format - Unlimited budget
        let dense_ctx = db
            .get_context_optimized(
                None,
                10,
                traz_core::OutputFormat::Dense,
                None,
                false,
                &everything,
            )
            .await
            .unwrap();
        assert!(dense_ctx.contains("traz|events:3"));
        assert!(dense_ctx.contains("Event A"));

        // 3. Budget Truncation (strict low token budget)
        // With a budget of 20 tokens, only the header should fit, truncating the rest
        let truncated_ctx = db
            .get_context_optimized(
                None,
                10,
                traz_core::OutputFormat::Markdown,
                Some(20),
                false,
                &everything,
            )
            .await
            .unwrap();
        assert!(traz_core::estimate_tokens(&truncated_ctx) <= 35);
        assert!(truncated_ctx.contains("# traz"));
        assert!(!truncated_ctx.contains("Event A")); // Should be truncated
    }

    #[tokio::test]
    async fn test_search_stemming() {
        let db = test_db().await;
        let e1 = Event::new(
            "t1".into(),
            "f1".into(),
            "Searching for items".into(),
            Some("He was coding yesterday".into()),
            None,
            None,
        );
        db.insert_event(&e1).await.unwrap();

        // "Search" should match "Searching" (stemmed variant)
        let results = db
            .search_events(
                "search",
                &crate::queries::read::SearchFilters::default(),
                10,
            )
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Searching for items");

        // "codes" should match "coding" (stemmed variant)
        let results2 = db
            .search_events("code", &crate::queries::read::SearchFilters::default(), 10)
            .await
            .unwrap();
        assert_eq!(results2.len(), 1);
        assert_eq!(results2[0].title, "Searching for items");
    }

    #[tokio::test]
    #[ignore = "Requires downloading embedding model"]
    async fn test_hybrid_search_filter_before_truncation() {
        let db = test_db_with_embeddings(true).await;

        // 9 semantically identical high-similarity events on "other"
        for i in 0..9 {
            let e = Event::new(
                "cursor".into(),
                "feature".into(),
                format!("Authentication database login flow {}", i),
                Some("Database reconnect during login session".into()),
                None,
                None,
            )
            .with_branch(Some("other".to_string()));
            db.insert_event(&e).await.unwrap();
        }

        // 1 slightly less similar event on "main"
        let target = Event::new(
            "cursor".into(),
            "feature".into(),
            "Auth login docs for main".into(),
            Some("Login documentation".into()),
            None,
            None,
        )
        .with_branch(Some("main".to_string()));
        let target_id = db.insert_event(&target).await.unwrap();

        let filters = crate::queries::read::SearchFilters {
            branch_names: Some(vec!["main"]),
            ..Default::default()
        };

        db.catch_up(10).await;
        let results = db.hybrid_search("login", &filters, 2).await.unwrap();

        assert!(
            !results.is_empty(),
            "Expected at least one result from branch 'main'"
        );
        assert_eq!(
            results[0].0.branch_name.as_deref(),
            Some("main"),
            "Top result should be from branch 'main', got: {:?}",
            results[0].0.branch_name
        );
        assert_eq!(results[0].0.id, Some(target_id));
    }
    #[tokio::test]
    async fn test_mark_checkpoint_records_owner() {
        let db = test_db().await;
        let owner = traz_core::EventOwner::new("claude-code");
        let id = db
            .mark_checkpoint(Some("main"), Some("Before refactor".into()), &owner)
            .await
            .unwrap();

        let cp = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(cp.tool, "claude-code");
        assert!(cp.agent_id.is_none());
        assert_eq!(cp.event_type, "checkpoint");
        assert_eq!(cp.is_checkpoint, Some(true));
        assert_eq!(cp.branch_name.as_deref(), Some("main"));
        assert_eq!(cp.title, "Before refactor");
        assert!(cp.summary.is_none());
    }

    #[tokio::test]
    async fn test_mark_checkpoint_records_subagent_owner() {
        let db = test_db().await;
        let owner = traz_core::EventOwner::new("cursor").with_agent(Some("planner".into()));
        let id = db
            .mark_checkpoint(Some("feat/x"), None, &owner)
            .await
            .unwrap();

        let cp = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(cp.tool, "cursor");
        assert_eq!(cp.agent_id.as_deref(), Some("planner"));
        assert_eq!(cp.title, "Memory Checkpoint");
    }

    #[tokio::test]
    async fn test_mark_checkpoint_long_message_keeps_full_summary() {
        let db = test_db().await;
        let message = format!("First line of the summary\n{}", "detail ".repeat(200));
        let id = db
            .mark_checkpoint(
                Some("main"),
                Some(message.clone()),
                &traz_core::EventOwner::new("cli"),
            )
            .await
            .unwrap();

        let cp = db.get_event(id).await.unwrap().unwrap();
        assert_eq!(cp.title, "First line of the summary");
        assert_eq!(cp.summary.as_deref(), Some(message.as_str()));
    }

    // ── Rollup: scope, preservation, integrity ──────────────────────────────

    mod rollup {
        use super::{test_db, test_db_with_embeddings};
        use crate::database::Db;
        use crate::{RollupError, RollupOutcome, RollupScope};
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;
        use traz_core::{Event, EventOwner};

        const MAIN: Option<&str> = Some("main");

        /// Insert an event (or a checkpoint) and return its ID.
        async fn put(
            db: &Db,
            tool: &str,
            agent: Option<&str>,
            branch: Option<&str>,
            title: &str,
            checkpoint: bool,
            parent: Option<i64>,
        ) -> i64 {
            let mut e = Event::new(
                tool.into(),
                if checkpoint { "checkpoint" } else { "note" }.into(),
                title.into(),
                Some(format!("Summary for {title}")),
                None,
                None,
            )
            .with_branch(branch.map(str::to_string))
            .with_parent(parent)
            .with_checkpoint(checkpoint);
            if let Some(a) = agent {
                e = e.with_agent(a.into());
            }
            db.insert_event(&e).await.unwrap()
        }

        async fn note(db: &Db, tool: &str, agent: &str, branch: Option<&str>, title: &str) -> i64 {
            put(db, tool, Some(agent), branch, title, false, None).await
        }

        async fn checkpoint(
            db: &Db,
            tool: &str,
            agent: &str,
            branch: Option<&str>,
            title: &str,
        ) -> i64 {
            put(db, tool, Some(agent), branch, title, true, None).await
        }

        async fn titles(db: &Db) -> HashSet<String> {
            db.get_all_events()
                .await
                .unwrap()
                .into_iter()
                .map(|e| e.title)
                .collect()
        }

        async fn rollup(
            db: &Db,
            scope: RollupScope<'_>,
            branch: Option<&str>,
            author: &str,
        ) -> anyhow::Result<RollupOutcome> {
            db.rollup_agent_memory(scope, branch, "Rolled-up work", &EventOwner::new(author))
                .await
        }

        fn exact<'a>(tool: &'a str, agent_id: &'a str) -> RollupScope<'a> {
            RollupScope::Exact { tool, agent_id }
        }

        fn rollup_error(e: anyhow::Error) -> RollupError {
            e.downcast_ref::<RollupError>()
                .unwrap_or_else(|| panic!("expected RollupError, got: {e:#}"))
                .clone()
        }

        /// No event's parent points at a missing event.
        async fn assert_no_dangling_parents(db: &Db) {
            let events = db.get_all_events().await.unwrap();
            let ids: HashSet<i64> = events.iter().filter_map(|e| e.id).collect();
            for e in &events {
                if let Some(p) = e.parent_event_id {
                    assert!(
                        ids.contains(&p),
                        "'{}' points at missing parent #{p}",
                        e.title
                    );
                }
            }
        }

        #[tokio::test]
        async fn preview_lists_exactly_what_the_rollup_deletes() {
            let db = test_db().await;
            let a = note(&db, "claude-code", "planner", MAIN, "step 1").await;
            checkpoint(&db, "claude-code", "planner", MAIN, "cp").await;
            let b = note(&db, "claude-code", "planner", MAIN, "step 2").await;
            note(&db, "claude-code", "coder", MAIN, "coder work").await;
            note(&db, "claude-code", "planner", None, "outside git").await;
            let before = titles(&db).await;

            let author = EventOwner::new("cli");
            for scope in [
                exact("claude-code", "planner"),
                RollupScope::UniqueTool {
                    agent_id: "planner",
                },
            ] {
                let preview = db.preview_rollup(scope, MAIN, &author).await.unwrap();
                assert_eq!(preview.tool(), "claude-code");
                assert_eq!(preview.event_ids(), &[a, b]);
            }
            assert_eq!(titles(&db).await, before, "previewing deletes nothing");
            assert!(db.conn.is_autocommit(), "transaction left open");

            // The confirmed rollup stays with the tool that was shown, even
            // if another tool has used the same agent ID since.
            let scope = RollupScope::UniqueTool {
                agent_id: "planner",
            };
            let preview = db.preview_rollup(scope, MAIN, &author).await.unwrap();
            note(&db, "cursor", "planner", MAIN, "cursor's planner").await;
            let out = db
                .rollup_previewed(&preview, "Planned", &author)
                .await
                .unwrap();
            assert_eq!(out.rolled_up_tool, "claude-code");
            assert_eq!(out.rolled_up_events, 2);
            let left = titles(&db).await;
            assert!(!left.contains("step 1") && !left.contains("step 2"));
            for kept in ["cp", "coder work", "outside git", "cursor's planner"] {
                assert!(left.contains(kept), "{kept}: {left:?}");
            }
            assert_no_dangling_parents(&db).await;
        }

        #[tokio::test]
        async fn confirmed_rollup_refuses_if_the_events_changed_since_the_preview() {
            let db = test_db().await;
            let author = EventOwner::new("cli");
            let scope = exact("claude-code", "planner");
            let shown = note(&db, "claude-code", "planner", MAIN, "shown").await;

            let preview = db.preview_rollup(scope, MAIN, &author).await.unwrap();
            assert!(db.delete_event(shown).await.unwrap());
            note(&db, "claude-code", "planner", MAIN, "replacement").await;
            let err = db
                .rollup_previewed(&preview, "Planned", &author)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("nothing was deleted"), "{err}");
            assert_eq!(
                rollup_error(err),
                RollupError::SelectionChanged {
                    previewed: 1,
                    now: 1
                }
            );
            // No summary was written either.
            assert_eq!(titles(&db).await, HashSet::from(["replacement".into()]));
            assert!(db.conn.is_autocommit(), "transaction left open");
        }

        #[tokio::test]
        async fn preview_fails_as_the_rollup_would() {
            let db = test_db().await;
            note(&db, "claude-code", "planner", MAIN, "a").await;
            note(&db, "cursor", "planner", MAIN, "b").await;
            checkpoint(&db, "cursor", "coder", MAIN, "only a checkpoint").await;
            let itself = EventOwner::new("cursor").with_agent(Some("planner".into()));

            for (scope, author) in [
                (
                    RollupScope::UniqueTool {
                        agent_id: "planner",
                    },
                    EventOwner::new("cli"),
                ),
                (exact("cursor", "coder"), EventOwner::new("cli")),
                (exact("cursor", "nobody"), EventOwner::new("cli")),
                (exact("cursor", "planner"), itself),
            ] {
                let previewed = db.preview_rollup(scope, MAIN, &author).await.unwrap_err();
                let performed = db
                    .rollup_agent_memory(scope, MAIN, "s", &author)
                    .await
                    .unwrap_err();
                assert_eq!(rollup_error(previewed), rollup_error(performed));
            }
            assert_eq!(titles(&db).await.len(), 3);
        }

        // 1, 14, 15, 16
        #[tokio::test]
        async fn same_agent_id_under_two_tools_only_target_tool_is_removed() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "cursor note").await;
            checkpoint(&db, "cursor", "planner", MAIN, "cursor cp").await;
            note(&db, "claude-code", "planner", MAIN, "claude note").await;
            checkpoint(&db, "claude-code", "planner", MAIN, "claude cp").await;

            let out = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();
            assert_eq!(out.rolled_up_events, 1);
            assert_eq!(out.rolled_up_tool, "cursor");

            let t = titles(&db).await;
            assert!(!t.contains("cursor note"));
            for kept in ["cursor cp", "claude note", "claude cp"] {
                assert!(t.contains(kept), "{kept} was deleted");
            }

            let summary = db.get_event(out.summary_event_id).await.unwrap().unwrap();
            assert_eq!(summary.tool, "cursor");
            assert_eq!(summary.agent_id, None);
            assert_eq!(summary.event_type, "summary");
            assert_eq!(summary.branch_name.as_deref(), Some("main"));
            let meta = summary.metadata.unwrap();
            assert_eq!(meta["rolled_up_agent_id"], "planner");
            assert_eq!(meta["rolled_up_tool"], "cursor");
            assert_eq!(meta["rolled_up_events"], 1);
        }

        // 2
        #[tokio::test]
        async fn same_tool_and_agent_on_two_branches_only_target_branch_is_removed() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "main note").await;
            note(&db, "cursor", "planner", Some("feat/x"), "feature note").await;

            rollup(&db, exact("cursor", "planner"), Some("feat/x"), "cursor")
                .await
                .unwrap();

            let t = titles(&db).await;
            assert!(t.contains("main note"));
            assert!(!t.contains("feature note"));
        }

        // 3
        #[tokio::test]
        async fn other_agents_of_the_same_tool_are_kept() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "planner note").await;
            note(&db, "cursor", "reviewer", MAIN, "reviewer note").await;
            put(&db, "cursor", None, MAIN, "main agent note", false, None).await;

            let out = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();
            assert_eq!(out.rolled_up_events, 1);
            let t = titles(&db).await;
            assert!(t.contains("reviewer note"));
            assert!(t.contains("main agent note"));
            assert!(!t.contains("planner note"));
        }

        // 4
        #[tokio::test]
        async fn target_checkpoints_are_kept() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "n1").await;
            checkpoint(&db, "cursor", "planner", MAIN, "cp").await;
            note(&db, "cursor", "planner", MAIN, "n2").await;

            let out = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();
            assert_eq!(out.rolled_up_events, 2);
            let t = titles(&db).await;
            assert!(t.contains("cp"));
            assert!(!t.contains("n1") && !t.contains("n2"));
            assert_no_dangling_parents(&db).await;
        }

        // 5
        #[tokio::test]
        async fn target_with_only_checkpoints_changes_nothing() {
            let db = test_db().await;
            checkpoint(&db, "cursor", "planner", MAIN, "cp1").await;
            checkpoint(&db, "cursor", "planner", MAIN, "cp2").await;

            let err = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap_err();
            assert_eq!(
                rollup_error(err),
                RollupError::NoEligibleEvents {
                    agent_id: "planner".into(),
                    tool: Some("cursor".into()),
                    checkpoints_kept: 2
                }
            );
            assert_eq!(
                db.get_all_events().await.unwrap().len(),
                2,
                "no summary written"
            );
        }

        // 6
        #[tokio::test]
        async fn null_branch_rollup_matches_null_branch_events() {
            let db = test_db().await;
            note(&db, "cursor", "planner", None, "unbranched").await;

            let out = rollup(&db, exact("cursor", "planner"), None, "cursor")
                .await
                .unwrap();
            assert_eq!(out.rolled_up_events, 1);
            let summary = db.get_event(out.summary_event_id).await.unwrap().unwrap();
            assert_eq!(summary.branch_name, None);
            assert!(!titles(&db).await.contains("unbranched"));
        }

        // 7
        #[tokio::test]
        async fn null_branch_and_main_are_isolated_both_ways() {
            let db = test_db().await;
            note(&db, "cursor", "planner", None, "unbranched").await;
            note(&db, "cursor", "planner", MAIN, "on main").await;

            rollup(&db, exact("cursor", "planner"), None, "cursor")
                .await
                .unwrap();
            let t = titles(&db).await;
            assert!(
                t.contains("on main"),
                "NULL-branch rollup must not touch main"
            );
            assert!(!t.contains("unbranched"));

            note(&db, "cursor", "planner", None, "unbranched 2").await;
            rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();
            let t = titles(&db).await;
            assert!(
                t.contains("unbranched 2"),
                "main rollup must not touch NULL branch"
            );
            assert!(!t.contains("on main"));
        }

        // 8 (DB side; the CLI wiring is tested in traz-cli)
        #[tokio::test]
        async fn author_may_differ_from_target_tool() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "cursor note").await;

            let out = rollup(&db, exact("cursor", "planner"), MAIN, "cli")
                .await
                .unwrap();
            let summary = db.get_event(out.summary_event_id).await.unwrap().unwrap();
            assert_eq!(summary.tool, "cli");
            assert_eq!(summary.metadata.unwrap()["rolled_up_tool"], "cursor");
        }

        // 9 (DB side)
        #[tokio::test]
        async fn unique_tool_scope_refuses_ambiguous_targets() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "a").await;
            note(&db, "claude-code", "planner", MAIN, "b").await;

            let err = rollup(
                &db,
                RollupScope::UniqueTool {
                    agent_id: "planner",
                },
                MAIN,
                "cli",
            )
            .await
            .unwrap_err();
            assert_eq!(
                rollup_error(err),
                RollupError::AmbiguousTarget {
                    agent_id: "planner".into(),
                    tools: vec!["claude-code".into(), "cursor".into()]
                }
            );
            assert_eq!(
                db.get_all_events().await.unwrap().len(),
                2,
                "nothing deleted"
            );
        }

        #[tokio::test]
        async fn unique_tool_scope_resolves_a_single_tool() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "a").await;
            // Another tool's checkpoint for the same agent is not a candidate.
            checkpoint(&db, "claude-code", "planner", MAIN, "cc cp").await;

            let out = rollup(
                &db,
                RollupScope::UniqueTool {
                    agent_id: "planner",
                },
                MAIN,
                "cli",
            )
            .await
            .unwrap();
            assert_eq!(out.rolled_up_tool, "cursor");
            assert!(titles(&db).await.contains("cc cp"));
        }

        // 11
        #[tokio::test]
        async fn no_matching_events_is_reported_and_changes_nothing() {
            let db = test_db().await;
            note(&db, "cursor", "other", MAIN, "x").await;

            let err = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap_err();
            assert_eq!(
                rollup_error(err),
                RollupError::NoEligibleEvents {
                    agent_id: "planner".into(),
                    tool: Some("cursor".into()),
                    checkpoints_kept: 0
                }
            );
            let err = rollup(
                &db,
                RollupScope::UniqueTool {
                    agent_id: "planner",
                },
                MAIN,
                "cli",
            )
            .await
            .unwrap_err();
            assert!(matches!(
                rollup_error(err),
                RollupError::NoEligibleEvents { tool: None, .. }
            ));
            assert_eq!(db.get_all_events().await.unwrap().len(), 1);
        }

        // 12
        #[tokio::test]
        async fn second_rollup_finds_nothing_and_keeps_the_first_summary() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "n").await;
            let first = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();

            let err = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap_err();
            assert!(matches!(
                rollup_error(err),
                RollupError::NoEligibleEvents { .. }
            ));
            assert!(
                db.get_event(first.summary_event_id)
                    .await
                    .unwrap()
                    .is_some()
            );
        }

        // 13
        #[tokio::test]
        async fn summary_owned_by_the_rolled_up_agent_is_rejected() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "n").await;
            let self_owner = EventOwner::new("cursor").with_agent(Some("planner".into()));

            for scope in [
                exact("cursor", "planner"),
                RollupScope::UniqueTool {
                    agent_id: "planner",
                },
            ] {
                let err = db
                    .rollup_agent_memory(scope, MAIN, "s", &self_owner)
                    .await
                    .unwrap_err();
                assert!(matches!(
                    rollup_error(err),
                    RollupError::SelfOwnedSummary { .. }
                ));
            }
            assert_eq!(
                db.get_all_events().await.unwrap().len(),
                1,
                "nothing deleted"
            );

            // The same agent ID under another tool is a different owner: allowed.
            let other = EventOwner::new("claude-code").with_agent(Some("planner".into()));
            db.rollup_agent_memory(exact("cursor", "planner"), MAIN, "s", &other)
                .await
                .unwrap();
        }

        // 17
        #[tokio::test]
        async fn failure_while_writing_the_summary_rolls_everything_back() {
            let db = test_db().await;
            let root = put(&db, "cursor", None, MAIN, "root", false, None).await;
            let doomed = put(
                &db,
                "cursor",
                Some("planner"),
                MAIN,
                "doomed",
                false,
                Some(root),
            )
            .await;
            let child = put(&db, "cursor", None, MAIN, "child", false, Some(doomed)).await;
            db.conn
                .execute_batch(
                    "CREATE TRIGGER fail_summary BEFORE INSERT ON events WHEN NEW.type = 'summary'
                     BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
                )
                .await
                .unwrap();

            let err = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap_err();
            assert!(format!("{err:#}").contains("injected failure"), "{err:#}");

            // Deletion and re-linking were rolled back.
            assert!(db.get_event(doomed).await.unwrap().is_some());
            let child = db.get_event(child).await.unwrap().unwrap();
            assert_eq!(child.parent_event_id, Some(doomed));
            assert_eq!(db.get_all_events().await.unwrap().len(), 3);
            assert!(db.conn.is_autocommit(), "transaction left open");

            // The connection is still usable.
            db.conn
                .execute("DROP TRIGGER fail_summary", ())
                .await
                .unwrap();
            rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();
        }

        // 18
        #[tokio::test]
        async fn references_are_relinked_and_unrelated_rows_untouched() {
            let db = test_db().await;
            // main: root <- p1 <- p2 <- after <- other, where p1/p2 are cursor/planner.
            let root = put(&db, "cursor", None, MAIN, "root", false, None).await;
            let p1 = put(
                &db,
                "cursor",
                Some("planner"),
                MAIN,
                "p1",
                false,
                Some(root),
            )
            .await;
            let p2 = put(&db, "cursor", Some("planner"), MAIN, "p2", false, Some(p1)).await;
            let after = put(&db, "cursor", None, MAIN, "after", false, Some(p2)).await;
            let other = put(
                &db,
                "claude-code",
                Some("planner"),
                MAIN,
                "other",
                false,
                Some(after),
            )
            .await;
            // A checkpoint of the target whose parent is doomed is kept and re-linked.
            let cp = put(&db, "cursor", Some("planner"), MAIN, "cp", true, Some(p2)).await;
            let feature = put(
                &db,
                "cursor",
                Some("planner"),
                Some("feat"),
                "feature",
                false,
                Some(root),
            )
            .await;
            let before: HashMap<i64, Event> = db
                .get_all_events()
                .await
                .unwrap()
                .into_iter()
                .map(|e| (e.id.unwrap(), e))
                .collect();

            let out = rollup(&db, exact("cursor", "planner"), MAIN, "cursor")
                .await
                .unwrap();
            assert_eq!(out.rolled_up_events, 2);
            assert_eq!(out.relinked_events, 2);

            let parent = |id| {
                let db = &db;
                async move { db.get_event(id).await.unwrap().unwrap().parent_event_id }
            };
            assert_eq!(parent(after).await, Some(root), "walks past p2 and p1");
            assert_eq!(parent(cp).await, Some(root));
            assert_eq!(parent(other).await, Some(after), "untouched");
            assert_eq!(parent(feature).await, Some(root), "other branch untouched");
            // The summary hangs off the latest surviving event on its own branch
            // (cp has the highest id on main; feature is on another branch).
            assert_eq!(parent(out.summary_event_id).await, Some(cp));

            // Every surviving row other than re-linked parents is byte-for-byte unchanged.
            for e in db.get_all_events().await.unwrap() {
                let id = e.id.unwrap();
                if id == out.summary_event_id {
                    continue;
                }
                let old = &before[&id];
                assert_eq!(
                    (
                        &e.uuid,
                        &e.tool,
                        &e.title,
                        &e.agent_id,
                        &e.branch_name,
                        e.is_checkpoint
                    ),
                    (
                        &old.uuid,
                        &old.tool,
                        &old.title,
                        &old.agent_id,
                        &old.branch_name,
                        old.is_checkpoint
                    )
                );
            }
            assert_no_dangling_parents(&db).await;
        }

        // 19
        #[tokio::test]
        async fn full_text_search_reflects_the_rollup() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "zebra migration plan").await;
            note(&db, "claude-code", "planner", MAIN, "zebra caching fix").await;

            let search = |q: &'static str| {
                let db = &db;
                async move {
                    db.hybrid_search(q, &crate::SearchFilters::default(), 10)
                        .await
                        .unwrap()
                        .into_iter()
                        .map(|(e, _)| e.title)
                        .collect::<Vec<_>>()
                }
            };
            assert_eq!(search("zebra").await.len(), 2);

            db.rollup_agent_memory(
                exact("cursor", "planner"),
                MAIN,
                "Okapi summary of the plan",
                &EventOwner::new("cursor"),
            )
            .await
            .unwrap();

            assert_eq!(search("zebra").await, vec!["zebra caching fix".to_string()]);
            assert_eq!(search("okapi").await.len(), 1, "summary is indexed");
            assert!(
                search("migration").await.is_empty(),
                "deleted event left the index"
            );
        }

        // 20
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_rollups_of_the_same_target_apply_once() {
            let db = Arc::new(test_db().await);
            for i in 0..5 {
                note(&db, "cursor", "planner", MAIN, &format!("n{i}")).await;
            }
            note(&db, "cursor", "keep", MAIN, "keep").await;

            let tasks: Vec<_> = (0..4)
                .map(|_| {
                    let db = Arc::clone(&db);
                    tokio::spawn(async move {
                        rollup(&db, exact("cursor", "planner"), MAIN, "cursor").await
                    })
                })
                .collect();
            let mut ok = Vec::new();
            for t in tasks {
                match t.await.unwrap() {
                    Ok(out) => ok.push(out),
                    Err(e) => assert!(matches!(
                        rollup_error(e),
                        RollupError::NoEligibleEvents { .. }
                    )),
                }
            }
            assert_eq!(ok.len(), 1, "exactly one rollup applies");
            assert_eq!(ok[0].rolled_up_events, 5);
            let events = db.get_all_events().await.unwrap();
            assert_eq!(events.len(), 2, "keep + one summary");
            assert_eq!(
                events.iter().filter(|e| e.event_type == "summary").count(),
                1
            );
        }

        #[tokio::test]
        #[ignore = "Requires downloading embedding model"]
        async fn rollup_with_embeddings_indexes_the_summary_and_drops_deleted_vectors() {
            let db = test_db_with_embeddings(true).await;
            note(
                &db,
                "cursor",
                "planner",
                MAIN,
                "Investigated flaky login tests",
            )
            .await;
            note(
                &db,
                "cursor",
                "planner",
                MAIN,
                "Mapped the session token flow",
            )
            .await;
            put(
                &db,
                "cursor",
                None,
                MAIN,
                "Redesigned the CSS grid",
                false,
                None,
            )
            .await;

            let vectors = |db: &Db| {
                let conn = db.conn.clone();
                async move {
                    let mut rows = conn
                        .query("SELECT COUNT(*) FROM event_embeddings", ())
                        .await
                        .unwrap();
                    rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap()
                }
            };
            assert_eq!(vectors(&db).await, 0);
            db.catch_up(10).await;
            assert_eq!(vectors(&db).await, 3);

            let out = db
                .rollup_agent_memory(
                    exact("cursor", "planner"),
                    MAIN,
                    "Authentication login session analysis",
                    &EventOwner::new("cursor"),
                )
                .await
                .unwrap();
            // Two vectors cascaded away with their events.
            assert_eq!(vectors(&db).await, 1);

            db.catch_up(10).await;
            assert_eq!(vectors(&db).await, 2);
            let hits = db
                .hybrid_search(
                    "login authentication session",
                    &crate::SearchFilters::default(),
                    5,
                )
                .await
                .unwrap();
            assert_eq!(
                hits.first().and_then(|(e, _)| e.id),
                Some(out.summary_event_id)
            );
        }

        #[tokio::test]
        async fn legacy_events_with_another_tool_name_are_not_matched() {
            // Before #32, traz_add stored the model's own tool claim; such rows
            // only match a rollup that names that exact tool.
            let db = test_db().await;
            note(&db, "Claude", "planner", MAIN, "legacy").await;
            let err = rollup(&db, exact("claude-code", "planner"), MAIN, "claude-code")
                .await
                .unwrap_err();
            assert!(matches!(
                rollup_error(err),
                RollupError::NoEligibleEvents { .. }
            ));
            assert!(titles(&db).await.contains("legacy"));
        }

        #[tokio::test]
        async fn invalid_input_is_rejected_before_any_change() {
            let db = test_db().await;
            note(&db, "cursor", "planner", MAIN, "n").await;
            assert!(
                rollup(&db, exact("", "planner"), MAIN, "cursor")
                    .await
                    .is_err()
            );
            assert!(
                rollup(&db, exact("cursor", "  "), MAIN, "cursor")
                    .await
                    .is_err()
            );
            assert!(
                rollup(&db, exact("cursor", "planner"), MAIN, "")
                    .await
                    .is_err()
            );
            let long = "x".repeat(crate::MAX_FIELD_LEN + 1);
            assert!(
                rollup(&db, exact(&long, "planner"), MAIN, "cursor")
                    .await
                    .is_err()
            );
            assert_eq!(db.get_all_events().await.unwrap().len(), 1);
        }
    }

    // ── Rollback: owner scope, branch scope, transactionality ───────────────

    mod rollback {
        use super::test_db;
        use crate::database::Db;
        use crate::{RollbackError, RollbackOutcome};
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;
        use traz_core::{Event, EventOwner};

        const MAIN: Option<&str> = Some("main");

        fn owner(tool: &str, agent: Option<&str>) -> EventOwner {
            EventOwner::new(tool).with_agent(agent.map(str::to_owned))
        }

        /// Insert a note written by `tool`/`agent` and return its ID. The
        /// parent is assigned automatically, as for every real write.
        async fn note(
            db: &Db,
            tool: &str,
            agent: Option<&str>,
            branch: Option<&str>,
            title: &str,
        ) -> i64 {
            let mut e = Event::new(tool.into(), "note".into(), title.into(), None, None, None)
                .with_branch(branch.map(str::to_owned));
            if let Some(a) = agent {
                e = e.with_agent(a.into());
            }
            db.insert_event(&e).await.unwrap()
        }

        async fn checkpoint(
            db: &Db,
            tool: &str,
            agent: Option<&str>,
            branch: Option<&str>,
            title: &str,
        ) -> i64 {
            db.mark_checkpoint(branch, Some(title.into()), &owner(tool, agent))
                .await
                .unwrap()
        }

        async fn rollback(
            db: &Db,
            tool: &str,
            agent: Option<&str>,
            branch: Option<&str>,
        ) -> anyhow::Result<RollbackOutcome> {
            db.rollback_to_checkpoint(&owner(tool, agent), branch).await
        }

        fn rollback_error(e: anyhow::Error) -> RollbackError {
            e.downcast_ref::<RollbackError>()
                .unwrap_or_else(|| panic!("expected RollbackError, got: {e:#}"))
                .clone()
        }

        async fn titles(db: &Db) -> HashSet<String> {
            db.get_all_events()
                .await
                .unwrap()
                .into_iter()
                .map(|e| e.title)
                .collect()
        }

        /// Every event's (id, parent), to compare whole-database state.
        async fn snapshot(db: &Db) -> HashMap<i64, Option<i64>> {
            db.get_all_events()
                .await
                .unwrap()
                .into_iter()
                .map(|e| (e.id.unwrap(), e.parent_event_id))
                .collect()
        }

        async fn assert_no_dangling_parents(db: &Db) {
            let events = snapshot(db).await;
            for (id, parent) in &events {
                if let Some(p) = parent {
                    assert!(
                        events.contains_key(p),
                        "#{id} points at missing parent #{p}"
                    );
                }
            }
        }

        async fn scalar(db: &Db, sql: &str) -> i64 {
            let mut rows = db.conn.query(sql, ()).await.unwrap();
            rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap()
        }

        #[tokio::test]
        async fn deletes_only_the_owners_events_after_its_checkpoint() {
            let db = test_db().await;
            note(&db, "claude-code", None, MAIN, "before").await;
            let cp = checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            note(&db, "claude-code", None, MAIN, "wrong path 1").await;
            note(&db, "claude-code", None, MAIN, "wrong path 2").await;

            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.checkpoint_id, cp);
            assert_eq!(out.deleted_events, 2);

            let t = titles(&db).await;
            assert_eq!(t, HashSet::from(["before".into(), "cp".into()]));
            assert_no_dangling_parents(&db).await;
        }

        #[tokio::test]
        async fn preview_lists_exactly_what_the_rollback_deletes() {
            let db = test_db().await;
            note(&db, "claude-code", None, MAIN, "before").await;
            let cp = checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            let a = note(&db, "claude-code", None, MAIN, "wrong 1").await;
            note(&db, "cursor", None, MAIN, "cursor work").await;
            note(&db, "claude-code", Some("planner"), MAIN, "planner work").await;
            note(&db, "claude-code", None, Some("feature"), "feature work").await;
            let b = note(&db, "claude-code", None, MAIN, "wrong 2").await;
            let before = snapshot(&db).await;

            let me = owner("claude-code", None);
            let preview = db.preview_rollback(&me, MAIN).await.unwrap();
            assert_eq!(preview.checkpoint_id(), cp);
            assert_eq!(preview.event_ids(), &[a, b]);
            assert_eq!(snapshot(&db).await, before, "previewing deletes nothing");
            assert!(db.conn.is_autocommit(), "transaction left open");

            // Other owners and branches carrying on does not change it.
            note(&db, "cursor", None, MAIN, "cursor meanwhile").await;
            note(&db, "claude-code", None, None, "outside meanwhile").await;
            let out = db.rollback_previewed(&preview).await.unwrap();
            assert_eq!((out.checkpoint_id, out.deleted_events), (cp, 2));
            let left = titles(&db).await;
            assert_eq!(left.len(), before.len(), "two added, two deleted");
            assert!(!left.contains("wrong 1") && !left.contains("wrong 2"));
            assert_no_dangling_parents(&db).await;
        }

        #[tokio::test]
        async fn confirmed_rollback_refuses_if_the_events_changed_since_the_preview() {
            let db = test_db().await;
            let me = owner("claude-code", None);
            checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            let shown = note(&db, "claude-code", None, MAIN, "shown").await;

            // One more event than was shown.
            let preview = db.preview_rollback(&me, MAIN).await.unwrap();
            note(&db, "claude-code", None, MAIN, "meanwhile").await;
            let before = snapshot(&db).await;
            let err = db.rollback_previewed(&preview).await.unwrap_err();
            assert!(err.to_string().contains("nothing was deleted"), "{err}");
            assert_eq!(
                rollback_error(err),
                RollbackError::SelectionChanged {
                    previewed: 1,
                    now: 2
                }
            );
            assert_eq!(snapshot(&db).await, before);
            assert!(db.conn.is_autocommit(), "transaction left open");

            // As many events as were shown, but not the same ones.
            let preview = db.preview_rollback(&me, MAIN).await.unwrap();
            assert!(db.delete_event(shown).await.unwrap());
            note(&db, "claude-code", None, MAIN, "replacement").await;
            let err = db.rollback_previewed(&preview).await.unwrap_err();
            assert_eq!(
                rollback_error(err),
                RollbackError::SelectionChanged {
                    previewed: 2,
                    now: 2
                }
            );

            // A fresh preview goes through.
            let preview = db.preview_rollback(&me, MAIN).await.unwrap();
            let out = db.rollback_previewed(&preview).await.unwrap();
            assert_eq!(out.deleted_events, 2);
            assert_eq!(titles(&db).await, HashSet::from(["cp".into()]));
        }

        #[tokio::test]
        async fn confirmed_rollback_refuses_if_its_checkpoint_changed_since_the_preview() {
            let db = test_db().await;
            let me = owner("claude-code", None);
            checkpoint(&db, "claude-code", None, MAIN, "cp 1").await;
            let second = checkpoint(&db, "claude-code", None, MAIN, "cp 2").await;
            note(&db, "claude-code", None, MAIN, "after").await;

            // Without the second checkpoint the same event would be deleted,
            // but memory would return to an older point than was shown.
            let preview = db.preview_rollback(&me, MAIN).await.unwrap();
            assert_eq!(preview.checkpoint_id(), second);
            assert!(db.delete_event(second).await.unwrap());
            let err = db.rollback_previewed(&preview).await.unwrap_err();
            assert_eq!(
                rollback_error(err),
                RollbackError::SelectionChanged {
                    previewed: 1,
                    now: 1
                }
            );

            // A new checkpoint keeps what was about to be forgotten.
            let preview = db.preview_rollback(&me, MAIN).await.unwrap();
            checkpoint(&db, "claude-code", None, MAIN, "cp 3").await;
            let err = db.rollback_previewed(&preview).await.unwrap_err();
            assert!(matches!(
                rollback_error(err),
                RollbackError::SelectionChanged {
                    previewed: 1,
                    now: 0
                }
            ));
            assert!(titles(&db).await.contains("after"));
        }

        #[tokio::test]
        async fn preview_fails_as_the_rollback_would() {
            let db = test_db().await;
            note(&db, "claude-code", None, MAIN, "work").await;
            checkpoint(&db, "cursor", None, MAIN, "cursor cp").await;
            let me = owner("claude-code", None);

            let previewed = db.preview_rollback(&me, MAIN).await.unwrap_err();
            let performed = db.rollback_to_checkpoint(&me, MAIN).await.unwrap_err();
            assert_eq!(rollback_error(previewed), rollback_error(performed));
            assert!(db.conn.is_autocommit(), "transaction left open");
            assert!(db.preview_rollback(&owner(" ", None), MAIN).await.is_err());
        }

        // Issue #8: a rollback by one agent does not delete another's events.
        #[tokio::test]
        async fn other_tools_events_after_the_checkpoint_are_kept() {
            let db = test_db().await;
            checkpoint(&db, "claude-code", None, MAIN, "claude cp").await;
            note(&db, "claude-code", None, MAIN, "claude after").await;
            note(&db, "cursor", None, MAIN, "cursor after").await;
            note(&db, "git", None, MAIN, "commit after").await;

            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            let t = titles(&db).await;
            assert!(!t.contains("claude after"));
            assert!(t.contains("cursor after"));
            assert!(t.contains("commit after"));
        }

        #[tokio::test]
        async fn main_agent_and_subagents_are_separate_owners() {
            let db = test_db().await;
            checkpoint(&db, "claude-code", None, MAIN, "main cp").await;
            checkpoint(&db, "claude-code", Some("planner"), MAIN, "planner cp").await;
            note(&db, "claude-code", None, MAIN, "main after").await;
            note(&db, "claude-code", Some("planner"), MAIN, "planner after").await;
            note(&db, "claude-code", Some("coder"), MAIN, "coder after").await;

            // The main agent's rollback leaves every subagent alone.
            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            let t = titles(&db).await;
            assert!(!t.contains("main after"));
            assert!(t.contains("planner after") && t.contains("coder after"));

            // A subagent's rollback deletes only that subagent's events.
            let out = rollback(&db, "claude-code", Some("planner"), MAIN)
                .await
                .unwrap();
            assert_eq!(out.deleted_events, 1);
            let t = titles(&db).await;
            assert!(!t.contains("planner after"));
            assert!(t.contains("coder after"));
            assert!(t.contains("main cp") && t.contains("planner cp"));
        }

        #[tokio::test]
        async fn same_agent_id_under_two_tools_rolls_back_independently() {
            let db = test_db().await;
            checkpoint(&db, "cursor", Some("planner"), MAIN, "cursor cp").await;
            checkpoint(&db, "claude-code", Some("planner"), MAIN, "claude cp").await;
            note(&db, "cursor", Some("planner"), MAIN, "cursor after").await;
            note(&db, "claude-code", Some("planner"), MAIN, "claude after").await;

            rollback(&db, "cursor", Some("planner"), MAIN)
                .await
                .unwrap();
            let t = titles(&db).await;
            assert!(!t.contains("cursor after"));
            assert!(t.contains("claude after"));

            rollback(&db, "claude-code", Some("planner"), MAIN)
                .await
                .unwrap();
            let t = titles(&db).await;
            assert!(!t.contains("claude after"));
            assert!(t.contains("cursor cp") && t.contains("claude cp"));
        }

        #[tokio::test]
        async fn returns_to_own_latest_checkpoint_and_keeps_every_checkpoint() {
            let db = test_db().await;
            checkpoint(&db, "claude-code", None, MAIN, "old cp").await;
            note(&db, "claude-code", None, MAIN, "between cps").await;
            let latest = checkpoint(&db, "claude-code", None, MAIN, "latest cp").await;
            // Another owner's later checkpoint is not a rollback target and
            // is never deleted.
            checkpoint(&db, "cursor", None, MAIN, "cursor cp").await;
            note(&db, "claude-code", None, MAIN, "after latest").await;

            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.checkpoint_id, latest);
            assert_eq!(out.deleted_events, 1);
            let t = titles(&db).await;
            for kept in ["old cp", "between cps", "latest cp", "cursor cp"] {
                assert!(t.contains(kept), "{kept} kept");
            }
            assert!(!t.contains("after latest"));
        }

        #[tokio::test]
        async fn branch_is_matched_exactly_including_no_branch() {
            let db = test_db().await;
            for branch in [MAIN, None, Some("feat/x")] {
                checkpoint(&db, "claude-code", None, branch, "cp").await;
            }
            note(&db, "claude-code", None, MAIN, "main after").await;
            note(&db, "claude-code", None, None, "nobranch after").await;
            note(&db, "claude-code", None, Some("feat/x"), "feat after").await;

            // Outside git (no branch) never touches `main`, and the reverse.
            let out = rollback(&db, "claude-code", None, None).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            let t = titles(&db).await;
            assert!(!t.contains("nobranch after"));
            assert!(t.contains("main after") && t.contains("feat after"));

            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            let t = titles(&db).await;
            assert!(!t.contains("main after"));
            assert!(t.contains("feat after"));
        }

        #[tokio::test]
        async fn detached_checkouts_do_not_share_a_scope() {
            let db = test_db().await;
            let a = Some("(detached at aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)");
            let b = Some("(detached at bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb)");
            checkpoint(&db, "claude-code", None, a, "cp a").await;
            checkpoint(&db, "claude-code", None, b, "cp b").await;
            note(&db, "claude-code", None, a, "after a").await;
            note(&db, "claude-code", None, b, "after b").await;

            rollback(&db, "claude-code", None, a).await.unwrap();
            let t = titles(&db).await;
            assert!(!t.contains("after a"));
            assert!(t.contains("after b"));
        }

        #[tokio::test]
        async fn outside_git_checkpoint_round_trips() {
            let db = test_db().await;
            let cp = checkpoint(&db, "cli", None, None, "cp").await;
            assert_eq!(db.get_event(cp).await.unwrap().unwrap().branch_name, None);
            note(&db, "cli", None, None, "after").await;

            let out = rollback(&db, "cli", None, None).await.unwrap();
            assert_eq!((out.checkpoint_id, out.deleted_events), (cp, 1));
        }

        #[tokio::test]
        async fn without_own_checkpoint_nothing_is_deleted() {
            let db = test_db().await;
            // A pre-#32 checkpoint was recorded as "traz": it belongs to no client.
            checkpoint(&db, "traz", None, MAIN, "legacy cp").await;
            checkpoint(&db, "cursor", None, MAIN, "cursor cp").await;
            checkpoint(&db, "claude-code", None, None, "no-branch cp").await;
            note(&db, "claude-code", None, MAIN, "after").await;
            let before = snapshot(&db).await;

            let err = rollback_error(rollback(&db, "claude-code", None, MAIN).await.unwrap_err());
            assert_eq!(
                err,
                RollbackError::NoCheckpoint {
                    owner: "claude-code".into(),
                    branch: Some("main".into()),
                    other_checkpoints: 2,
                }
            );
            let msg = err.to_string();
            assert!(msg.contains("nothing was deleted"), "{msg}");
            assert!(msg.contains("2 checkpoint(s)"), "{msg}");
            assert_eq!(snapshot(&db).await, before);

            // A subagent does not fall back to its parent's checkpoint.
            checkpoint(&db, "claude-code", None, MAIN, "main cp").await;
            note(&db, "claude-code", Some("planner"), MAIN, "planner after").await;
            let err = rollback_error(
                rollback(&db, "claude-code", Some("planner"), MAIN)
                    .await
                    .unwrap_err(),
            );
            assert!(
                matches!(err, RollbackError::NoCheckpoint { ref owner, .. } if owner == "claude-code/planner"),
                "{err:?}"
            );
            assert!(titles(&db).await.contains("planner after"));
        }

        #[tokio::test]
        async fn nothing_after_the_checkpoint_is_a_successful_no_op() {
            let db = test_db().await;
            let cp = checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            note(&db, "cursor", None, MAIN, "cursor after").await;
            let before = snapshot(&db).await;

            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(
                out,
                RollbackOutcome {
                    checkpoint_id: cp,
                    deleted_events: 0,
                    relinked_events: 0
                }
            );
            assert_eq!(snapshot(&db).await, before);
        }

        #[tokio::test]
        async fn survivors_are_relinked_past_deleted_events() {
            let db = test_db().await;
            let cp = checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            // Each write's parent is the previous event on the branch, so the
            // chain is cp <- c1 <- c2 <- cursor <- c3 <- git.
            note(&db, "claude-code", None, MAIN, "c1").await;
            note(&db, "claude-code", None, MAIN, "c2").await;
            let cursor = note(&db, "cursor", None, MAIN, "cursor").await;
            note(&db, "claude-code", None, MAIN, "c3").await;
            let git = note(&db, "git", None, MAIN, "git").await;

            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.deleted_events, 3);
            assert_eq!(out.relinked_events, 2);

            let after = snapshot(&db).await;
            assert_eq!(after[&cursor], Some(cp), "cursor skips c2 and c1");
            assert_eq!(after[&git], Some(cursor), "git skips c3");
            assert_no_dangling_parents(&db).await;
        }

        #[tokio::test]
        async fn embeddings_and_search_index_go_with_deleted_events() {
            let db = test_db().await;
            // Embeddings must go even on a connection where `ON DELETE
            // CASCADE` does not run.
            db.conn
                .execute("PRAGMA foreign_keys = OFF", ())
                .await
                .unwrap();
            assert_eq!(scalar(&db, "PRAGMA foreign_keys").await, 0);
            checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            let doomed = note(&db, "claude-code", None, MAIN, "zebra doomed").await;
            let kept = note(&db, "cursor", None, MAIN, "zebra kept").await;
            for id in [doomed, kept] {
                db.conn
                    .execute(
                        "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                         VALUES (?1, x'00000000', 'test', '2026-01-01T00:00:00Z')",
                        libsql::params![id],
                    )
                    .await
                    .unwrap();
            }

            rollback(&db, "claude-code", None, MAIN).await.unwrap();

            assert_eq!(
                scalar(
                    &db,
                    &format!("SELECT COUNT(*) FROM event_embeddings WHERE event_id = {doomed}")
                )
                .await,
                0
            );
            assert_eq!(
                scalar(
                    &db,
                    &format!("SELECT COUNT(*) FROM event_embeddings WHERE event_id = {kept}")
                )
                .await,
                1
            );
            let found: Vec<i64> = db
                .search_events("zebra", &Default::default(), 10)
                .await
                .unwrap()
                .into_iter()
                .filter_map(|e| e.id)
                .collect();
            assert_eq!(found, vec![kept]);
        }

        // Issue #9: a failed rollback does not persist partial deletions.
        #[tokio::test]
        async fn failure_part_way_leaves_everything_unchanged() {
            let db = test_db().await;
            checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            let first = note(&db, "claude-code", None, MAIN, "first").await;
            note(&db, "cursor", None, MAIN, "cursor child").await;
            note(&db, "claude-code", None, MAIN, "boom").await;
            db.conn
                .execute(
                    "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                     VALUES (?1, x'00000000', 'test', '2026-01-01T00:00:00Z')",
                    libsql::params![first],
                )
                .await
                .unwrap();
            let before = snapshot(&db).await;

            // The re-link has already run when the delete fails on one row.
            for trigger in [
                "CREATE TRIGGER fail_rollback BEFORE DELETE ON events WHEN OLD.title = 'boom'
                 BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
                "CREATE TRIGGER fail_rollback BEFORE UPDATE OF parent_event_id ON events
                 BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
            ] {
                db.conn.execute(trigger, ()).await.unwrap();
                let err = rollback(&db, "claude-code", None, MAIN).await.unwrap_err();
                assert!(format!("{err:#}").contains("injected failure"), "{err:#}");
                assert!(db.conn.is_autocommit(), "transaction left open");
                db.conn
                    .execute("DROP TRIGGER fail_rollback", ())
                    .await
                    .unwrap();

                assert_eq!(snapshot(&db).await, before, "events and parents unchanged");
                assert_eq!(
                    scalar(&db, "SELECT COUNT(*) FROM event_embeddings").await,
                    1
                );
                let found = db
                    .search_events("first", &Default::default(), 10)
                    .await
                    .unwrap();
                assert_eq!(found.len(), 1, "search index unchanged");
            }

            // Once the fault is gone the same rollback succeeds.
            let out = rollback(&db, "claude-code", None, MAIN).await.unwrap();
            assert_eq!(out.deleted_events, 2);
            assert_eq!(
                scalar(&db, "SELECT COUNT(*) FROM event_embeddings").await,
                0
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_rollbacks_delete_each_event_once() {
            let db = Arc::new(test_db().await);
            checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            for i in 0..10 {
                note(&db, "claude-code", None, MAIN, &format!("after {i}")).await;
            }

            let tasks: Vec<_> = (0..4)
                .map(|_| {
                    let db = Arc::clone(&db);
                    tokio::spawn(async move { rollback(&db, "claude-code", None, MAIN).await })
                })
                .collect();
            let mut deleted = Vec::new();
            for t in tasks {
                deleted.push(t.await.unwrap().unwrap().deleted_events);
            }
            deleted.sort();
            assert_eq!(deleted, vec![0, 0, 0, 10]);
            assert_eq!(titles(&db).await, HashSet::from(["cp".to_string()]));
        }

        #[tokio::test]
        async fn invalid_owner_or_branch_is_rejected_before_any_change() {
            let db = test_db().await;
            checkpoint(&db, "claude-code", None, MAIN, "cp").await;
            note(&db, "claude-code", None, MAIN, "after").await;

            assert!(rollback(&db, "", None, MAIN).await.is_err());
            assert!(rollback(&db, "  ", None, MAIN).await.is_err());
            let long = "b".repeat(crate::MAX_FIELD_LEN + 1);
            assert!(
                rollback(&db, "claude-code", None, Some(&long))
                    .await
                    .is_err()
            );
            assert!(
                rollback(&db, "claude-code", Some(&long), MAIN)
                    .await
                    .is_err()
            );
            assert_eq!(db.get_all_events().await.unwrap().len(), 2);
        }
    }

    mod rewind {
        use super::test_db;
        use crate::database::Db;
        use crate::{RewindError, RewindOutcome, RewindScope};
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;
        use traz_core::{Event, EventOwner};

        const MAIN: Option<&str> = Some("main");
        const FEATURE_A: Option<&str> = Some("feature-a");
        const FEATURE_B: Option<&str> = Some("feature-b");

        fn on(branch: Option<&str>) -> RewindScope<'_> {
            RewindScope::Branch(branch)
        }

        /// Insert a note on `branch` and return its ID. The parent is assigned
        /// automatically, as for every real write.
        async fn note(db: &Db, tool: &str, branch: Option<&str>, title: &str) -> i64 {
            let e = Event::new(tool.into(), "note".into(), title.into(), None, None, None)
                .with_branch(branch.map(str::to_owned));
            db.insert_event(&e).await.unwrap()
        }

        async fn rewind(
            db: &Db,
            anchor: i64,
            scope: RewindScope<'_>,
        ) -> anyhow::Result<RewindOutcome> {
            db.rewind_to(anchor, scope).await
        }

        fn rewind_error(e: anyhow::Error) -> RewindError {
            e.downcast_ref::<RewindError>()
                .unwrap_or_else(|| panic!("expected RewindError, got: {e:#}"))
                .clone()
        }

        async fn titles(db: &Db) -> HashSet<String> {
            db.get_all_events()
                .await
                .unwrap()
                .into_iter()
                .map(|e| e.title)
                .collect()
        }

        fn set(items: &[&str]) -> HashSet<String> {
            items.iter().map(|s| s.to_string()).collect()
        }

        async fn snapshot(db: &Db) -> HashMap<i64, Option<i64>> {
            db.get_all_events()
                .await
                .unwrap()
                .into_iter()
                .map(|e| (e.id.unwrap(), e.parent_event_id))
                .collect()
        }

        async fn assert_no_dangling_parents(db: &Db) {
            let events = snapshot(db).await;
            for (id, parent) in &events {
                if let Some(p) = parent {
                    assert!(
                        events.contains_key(p),
                        "#{id} points at missing parent #{p}"
                    );
                }
            }
        }

        async fn scalar(db: &Db, sql: &str) -> i64 {
            let mut rows = db.conn.query(sql, ()).await.unwrap();
            rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap()
        }

        // Issue #33 acceptance: rewinding `feature-a` leaves `main` and
        // `feature-b` untouched.
        #[tokio::test]
        async fn rewinding_one_branch_leaves_other_branches_untouched() {
            let db = test_db().await;
            note(&db, "cli", MAIN, "main before").await;
            let anchor = note(&db, "cli", FEATURE_A, "a anchor").await;
            note(&db, "cli", MAIN, "main after").await;
            note(&db, "cli", FEATURE_A, "a after 1").await;
            note(&db, "cli", FEATURE_B, "b after").await;
            note(&db, "cli", None, "no branch after").await;
            note(&db, "cli", FEATURE_A, "a after 2").await;

            let out = rewind(&db, anchor, on(FEATURE_A)).await.unwrap();
            assert_eq!(out.anchor_id, anchor);
            assert_eq!(out.deleted_events, 2);
            assert_eq!(
                titles(&db).await,
                set(&[
                    "main before",
                    "a anchor",
                    "main after",
                    "b after",
                    "no branch after"
                ])
            );
            assert_no_dangling_parents(&db).await;
        }

        // Issue #33 acceptance: `--all-branches` reproduces the old behaviour,
        // deleting every later event on every branch (and outside git).
        #[tokio::test]
        async fn all_branches_deletes_every_later_event() {
            let db = test_db().await;
            note(&db, "cli", MAIN, "main before").await;
            let anchor = note(&db, "cli", FEATURE_A, "a anchor").await;
            note(&db, "cli", MAIN, "main after").await;
            note(&db, "cli", FEATURE_B, "b after").await;
            note(&db, "cli", None, "no branch after").await;
            note(&db, "cli", FEATURE_A, "a after").await;

            let out = rewind(&db, anchor, RewindScope::AllBranches).await.unwrap();
            assert_eq!(out.deleted_events, 4);
            assert_eq!(titles(&db).await, set(&["main before", "a anchor"]));
            let remaining: Vec<i64> = snapshot(&db).await.into_keys().collect();
            assert!(remaining.iter().all(|id| *id <= anchor));
        }

        #[tokio::test]
        async fn all_branches_accepts_an_anchor_on_any_branch() {
            let db = test_db().await;
            let anchor = note(&db, "cli", None, "outside git").await;
            note(&db, "cli", MAIN, "main after").await;

            let out = rewind(&db, anchor, RewindScope::AllBranches).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            assert_eq!(titles(&db).await, set(&["outside git"]));
        }

        // A rewind is a reset of the branch, not of one client: every tool's
        // and agent's later events go, checkpoints included. The anchor stays.
        #[tokio::test]
        async fn branch_rewind_removes_all_writers_and_checkpoints_after_the_anchor() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            note(&db, "cursor", MAIN, "cursor after").await;
            let sub = Event::new(
                "claude-code".into(),
                "note".into(),
                "subagent after".into(),
                None,
                None,
                None,
            )
            .with_branch(Some("main".into()))
            .with_agent("explorer".into());
            db.insert_event(&sub).await.unwrap();
            db.mark_checkpoint(MAIN, Some("cp after".into()), &EventOwner::new("cursor"))
                .await
                .unwrap();

            let out = rewind(&db, anchor, on(MAIN)).await.unwrap();
            assert_eq!(out.deleted_events, 3);
            assert_eq!(titles(&db).await, set(&["anchor"]));
        }

        #[tokio::test]
        async fn no_branch_scope_matches_only_events_outside_git() {
            let db = test_db().await;
            let anchor = note(&db, "cli", None, "outside anchor").await;
            note(&db, "cli", MAIN, "main after").await;
            note(&db, "cli", None, "outside after").await;

            let out = rewind(&db, anchor, on(None)).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            assert_eq!(titles(&db).await, set(&["outside anchor", "main after"]));
        }

        #[tokio::test]
        async fn anchor_on_another_branch_is_refused_and_nothing_is_deleted() {
            let db = test_db().await;
            let on_main = note(&db, "cli", MAIN, "main anchor").await;
            let outside = note(&db, "cli", None, "outside anchor").await;
            note(&db, "cli", FEATURE_A, "a after").await;
            note(&db, "cli", MAIN, "main after").await;
            let before = snapshot(&db).await;

            for (anchor, anchor_branch, scope_branch) in [
                (on_main, MAIN, FEATURE_A),
                (outside, None, FEATURE_A),
                (on_main, MAIN, None),
            ] {
                let err = rewind(&db, anchor, on(scope_branch)).await.unwrap_err();
                assert!(format!("{err}").contains("nothing was deleted"), "{err}");
                assert_eq!(
                    rewind_error(err),
                    RewindError::AnchorOnOtherBranch {
                        anchor_id: anchor,
                        anchor_branch: anchor_branch.map(str::to_owned),
                        branch: scope_branch.map(str::to_owned),
                    }
                );
                assert!(db.preview_rewind(anchor, on(scope_branch)).await.is_err());
            }
            assert_eq!(snapshot(&db).await, before);
            assert!(db.conn.is_autocommit(), "transaction left open");
        }

        #[tokio::test]
        async fn missing_anchor_is_refused_in_every_scope() {
            let db = test_db().await;
            let id = note(&db, "cli", MAIN, "only").await;
            let missing = id + 100;

            for scope in [on(MAIN), on(None), RewindScope::AllBranches] {
                let err = rewind(&db, missing, scope).await.unwrap_err();
                assert_eq!(
                    rewind_error(err),
                    RewindError::AnchorNotFound { anchor_id: missing }
                );
                assert!(db.preview_rewind(missing, scope).await.is_err());
            }
            assert_eq!(titles(&db).await, set(&["only"]));
        }

        #[tokio::test]
        async fn nothing_after_the_anchor_is_a_successful_no_op() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            note(&db, "cli", FEATURE_A, "a after").await;

            let out = rewind(&db, anchor, on(MAIN)).await.unwrap();
            assert_eq!(
                out,
                RewindOutcome {
                    anchor_id: anchor,
                    deleted_events: 0,
                    relinked_events: 0
                }
            );
            assert_eq!(titles(&db).await, set(&["anchor", "a after"]));
        }

        #[tokio::test]
        async fn preview_lists_exactly_what_the_rewind_deletes() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            let mut on_main = Vec::new();
            let mut everywhere = Vec::new();
            for i in 0..3 {
                let m = note(&db, "cli", MAIN, &format!("main {i}")).await;
                let a = note(&db, "cli", FEATURE_A, &format!("a {i}")).await;
                on_main.push(m);
                everywhere.extend([m, a]);
            }

            let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();
            assert_eq!(preview.anchor_id(), anchor);
            assert_eq!(preview.scope(), on(MAIN));
            assert_eq!(preview.event_ids(), on_main.as_slice());
            assert_eq!(preview.event_count(), 3);
            let all = db
                .preview_rewind(anchor, RewindScope::AllBranches)
                .await
                .unwrap();
            assert_eq!(all.scope(), RewindScope::AllBranches);
            assert_eq!(all.event_ids(), everywhere.as_slice());
            // Previewing deletes nothing.
            assert_eq!(db.get_all_events().await.unwrap().len(), 7);

            let out = db.rewind_previewed(&preview).await.unwrap();
            assert_eq!(out.deleted_events, 3);
            assert_eq!(titles(&db).await, set(&["anchor", "a 0", "a 1", "a 2"]));
        }

        // Review of #51, P1: an event written after the prompt was shown is
        // never deleted unseen. Covers both reproduced cases: a preview of 0
        // and a preview of 1, each followed by one new event.
        #[tokio::test]
        async fn confirmed_rewind_refuses_if_an_event_was_added_since_the_preview() {
            for already_after in [0, 1] {
                let db = test_db().await;
                let anchor = note(&db, "cli", MAIN, "anchor").await;
                for i in 0..already_after {
                    note(&db, "cli", MAIN, &format!("shown {i}")).await;
                }
                let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();
                assert_eq!(preview.event_count(), already_after);

                note(&db, "claude-code", MAIN, "written while confirming").await;
                let before = snapshot(&db).await;

                let err = db.rewind_previewed(&preview).await.unwrap_err();
                assert!(format!("{err}").contains("nothing was deleted"), "{err}");
                assert_eq!(
                    rewind_error(err),
                    RewindError::SelectionChanged {
                        anchor_id: anchor,
                        previewed: already_after,
                        now: already_after + 1,
                    }
                );
                assert_eq!(snapshot(&db).await, before, "nothing deleted");
                assert!(db.conn.is_autocommit(), "transaction left open");

                // A fresh preview shows the new event and can be confirmed.
                let again = db.preview_rewind(anchor, on(MAIN)).await.unwrap();
                assert_eq!(again.event_count(), already_after + 1);
                let out = db.rewind_previewed(&again).await.unwrap();
                assert_eq!(out.deleted_events, already_after + 1);
                assert_eq!(titles(&db).await, set(&["anchor"]));
            }
        }

        // Review of #51, P1, third case: the count is unchanged but the event
        // is a different one. Comparing counts alone would delete it.
        #[tokio::test]
        async fn confirmed_rewind_refuses_if_an_event_was_swapped_since_the_preview() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            let shown = note(&db, "cli", MAIN, "shown").await;
            let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();

            assert!(db.delete_event(shown).await.unwrap());
            note(&db, "claude-code", MAIN, "replacement").await;

            let err = db.rewind_previewed(&preview).await.unwrap_err();
            assert_eq!(
                rewind_error(err),
                RewindError::SelectionChanged {
                    anchor_id: anchor,
                    previewed: 1,
                    now: 1,
                }
            );
            assert_eq!(titles(&db).await, set(&["anchor", "replacement"]));
        }

        #[tokio::test]
        async fn confirmed_rewind_refuses_if_events_were_removed_since_the_preview() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            let gone = note(&db, "cli", MAIN, "gone").await;
            note(&db, "cli", MAIN, "kept").await;
            let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();

            assert!(db.delete_event(gone).await.unwrap());
            let err = db.rewind_previewed(&preview).await.unwrap_err();
            assert!(matches!(
                rewind_error(err),
                RewindError::SelectionChanged {
                    previewed: 2,
                    now: 1,
                    ..
                }
            ));
            assert_eq!(titles(&db).await, set(&["anchor", "kept"]));
        }

        // Activity outside the rewind's scope doesn't change what it deletes,
        // so it doesn't invalidate the confirmation.
        #[tokio::test]
        async fn activity_on_other_branches_does_not_invalidate_a_preview() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            note(&db, "cli", MAIN, "shown").await;
            let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();

            note(&db, "cursor", FEATURE_A, "a meanwhile").await;
            note(&db, "cursor", None, "outside meanwhile").await;

            let out = db.rewind_previewed(&preview).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            assert_eq!(
                titles(&db).await,
                set(&["anchor", "a meanwhile", "outside meanwhile"])
            );
        }

        #[tokio::test]
        async fn confirmed_rewind_rechecks_the_anchor() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            note(&db, "cli", MAIN, "after").await;
            let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();

            assert!(db.delete_event(anchor).await.unwrap());
            let err = db.rewind_previewed(&preview).await.unwrap_err();
            assert_eq!(
                rewind_error(err),
                RewindError::AnchorNotFound { anchor_id: anchor }
            );
            assert_eq!(titles(&db).await, set(&["after"]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn one_preview_confirmed_twice_deletes_once() {
            let db = Arc::new(test_db().await);
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            for i in 0..5 {
                note(&db, "cli", MAIN, &format!("after {i}")).await;
            }
            let preview = db.preview_rewind(anchor, on(MAIN)).await.unwrap();

            let tasks: Vec<_> = (0..2)
                .map(|_| {
                    let db = Arc::clone(&db);
                    let preview = preview.clone();
                    tokio::spawn(async move { db.rewind_previewed(&preview).await })
                })
                .collect();
            let mut results = Vec::new();
            for t in tasks {
                results.push(t.await.unwrap());
            }
            let deleted: Vec<u64> = results
                .iter()
                .filter_map(|r| r.as_ref().ok().map(|o| o.deleted_events))
                .collect();
            assert_eq!(deleted, vec![5], "exactly one confirmation deletes");
            let refused = results.into_iter().find_map(|r| r.err()).unwrap();
            assert!(matches!(
                rewind_error(refused),
                RewindError::SelectionChanged {
                    previewed: 5,
                    now: 0,
                    ..
                }
            ));
            assert_eq!(titles(&db).await, set(&["anchor"]));
        }

        // A new branch's first event is parented to the latest `main` event,
        // so rewinding `main` can delete a parent that another branch still
        // points at. That branch's events are re-linked, never left dangling.
        #[tokio::test]
        async fn survivors_on_other_branches_are_relinked_past_deleted_events() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            let doomed = note(&db, "cli", MAIN, "main after").await;
            let fork = note(&db, "cli", FEATURE_A, "a first").await;
            assert_eq!(
                db.get_event(fork).await.unwrap().unwrap().parent_event_id,
                Some(doomed),
                "precondition: the feature branch forks from the doomed event"
            );

            let out = rewind(&db, anchor, on(MAIN)).await.unwrap();
            assert_eq!(out.deleted_events, 1);
            assert_eq!(out.relinked_events, 1);
            assert_eq!(
                db.get_event(fork).await.unwrap().unwrap().parent_event_id,
                Some(anchor)
            );
            assert_no_dangling_parents(&db).await;
        }

        #[tokio::test]
        async fn embeddings_and_search_index_go_with_deleted_events() {
            let db = test_db().await;
            // Embeddings must go even on a connection where `ON DELETE
            // CASCADE` does not run.
            db.conn
                .execute("PRAGMA foreign_keys = OFF", ())
                .await
                .unwrap();
            assert_eq!(scalar(&db, "PRAGMA foreign_keys").await, 0);
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            let doomed = note(&db, "cli", MAIN, "zebra doomed").await;
            let kept = note(&db, "cli", FEATURE_A, "zebra kept").await;
            for id in [doomed, kept] {
                db.conn
                    .execute(
                        "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                         VALUES (?1, x'00000000', 'test', '2026-01-01T00:00:00Z')",
                        libsql::params![id],
                    )
                    .await
                    .unwrap();
            }

            rewind(&db, anchor, on(MAIN)).await.unwrap();

            assert_eq!(
                scalar(
                    &db,
                    &format!("SELECT COUNT(*) FROM event_embeddings WHERE event_id = {doomed}")
                )
                .await,
                0
            );
            assert_eq!(
                scalar(
                    &db,
                    &format!("SELECT COUNT(*) FROM event_embeddings WHERE event_id = {kept}")
                )
                .await,
                1
            );
            let found: Vec<i64> = db
                .search_events("zebra", &Default::default(), 10)
                .await
                .unwrap()
                .into_iter()
                .filter_map(|e| e.id)
                .collect();
            assert_eq!(found, vec![kept]);
        }

        #[tokio::test]
        async fn failure_part_way_leaves_everything_unchanged() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            let first = note(&db, "cli", MAIN, "first").await;
            note(&db, "cli", FEATURE_A, "a child").await;
            note(&db, "cli", MAIN, "boom").await;
            db.conn
                .execute(
                    "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                     VALUES (?1, x'00000000', 'test', '2026-01-01T00:00:00Z')",
                    libsql::params![first],
                )
                .await
                .unwrap();
            let before = snapshot(&db).await;

            for trigger in [
                // The re-link and the embedding delete have run by now.
                "CREATE TRIGGER fail_rewind BEFORE DELETE ON events WHEN OLD.title = 'boom'
                 BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
                "CREATE TRIGGER fail_rewind BEFORE UPDATE OF parent_event_id ON events
                 BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
            ] {
                db.conn.execute(trigger, ()).await.unwrap();
                let err = rewind(&db, anchor, on(MAIN)).await.unwrap_err();
                assert!(format!("{err:#}").contains("injected failure"), "{err:#}");
                assert!(db.conn.is_autocommit(), "transaction left open");
                db.conn
                    .execute("DROP TRIGGER fail_rewind", ())
                    .await
                    .unwrap();

                assert_eq!(snapshot(&db).await, before, "events and parents unchanged");
                assert_eq!(
                    scalar(&db, "SELECT COUNT(*) FROM event_embeddings").await,
                    1
                );
                let found = db
                    .search_events("first", &Default::default(), 10)
                    .await
                    .unwrap();
                assert_eq!(found.len(), 1, "search index unchanged");
            }

            let out = rewind(&db, anchor, on(MAIN)).await.unwrap();
            assert_eq!(out.deleted_events, 2);
            assert_eq!(out.relinked_events, 1);
            assert_no_dangling_parents(&db).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_rewinds_delete_each_event_once() {
            let db = Arc::new(test_db().await);
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            for i in 0..10 {
                note(&db, "cli", MAIN, &format!("after {i}")).await;
            }

            let tasks: Vec<_> = (0..4)
                .map(|_| {
                    let db = Arc::clone(&db);
                    tokio::spawn(async move { rewind(&db, anchor, on(MAIN)).await })
                })
                .collect();
            let mut deleted = Vec::new();
            for t in tasks {
                deleted.push(t.await.unwrap().unwrap().deleted_events);
            }
            deleted.sort();
            assert_eq!(deleted, vec![0, 0, 0, 10]);
            assert_eq!(titles(&db).await, set(&["anchor"]));
        }

        #[tokio::test]
        async fn invalid_branch_is_rejected_before_any_change() {
            let db = test_db().await;
            let anchor = note(&db, "cli", MAIN, "anchor").await;
            note(&db, "cli", MAIN, "after").await;

            let long = "b".repeat(crate::MAX_FIELD_LEN + 1);
            assert!(rewind(&db, anchor, on(Some(&long))).await.is_err());
            assert!(db.preview_rewind(anchor, on(Some(&long))).await.is_err());
            assert_eq!(db.get_all_events().await.unwrap().len(), 2);
        }
    }

    /// #37: compress previews exactly what it removes and keeps the gist of
    /// it in the epoch, instead of a placeholder.
    mod compress {
        use super::*;
        use crate::queries::helpers::MAX_SUMMARY_LEN;
        use crate::{CompressError, MAX_COMPRESS_DAYS, MAX_COMPRESS_SUMMARY};

        async fn old(db: &Db, title: &str, days: i64, branch: Option<&str>) -> i64 {
            let mut event = sample_event("claude-code", "bug_fix", title)
                .with_branch(branch.map(str::to_owned));
            event.timestamp = chrono::Utc::now() - chrono::Duration::days(days);
            db.insert_event(&event).await.unwrap()
        }

        async fn ids(db: &Db) -> Vec<i64> {
            let mut ids: Vec<i64> = db
                .get_all_events()
                .await
                .unwrap()
                .into_iter()
                .filter_map(|e| e.id)
                .collect();
            ids.sort_unstable();
            ids
        }

        #[tokio::test]
        async fn previewed_compress_removes_exactly_the_preview_and_keeps_a_digest() {
            let db = test_db().await;
            let a = old(&db, "Fix login race", 40, Some("main")).await;
            let b = old(&db, "Fix token refresh", 20, None).await;
            let recent = old(&db, "Recent work", 2, Some("main")).await;

            let preview = db.preview_compress(14).await.unwrap();
            assert_eq!(preview.event_ids(), &[a, b]);
            assert_eq!(preview.older_than_days(), 14);
            let (first, last) = preview.time_range().unwrap();
            assert!(first < last, "{first} {last}");

            let outcome = db
                .compress_previewed(&preview, Some("  Auth hardening sprint  "))
                .await
                .unwrap();
            assert_eq!(outcome.compressed_events, 2);
            let epoch = outcome.epoch_event_id.unwrap();
            assert_eq!(ids(&db).await, vec![recent, epoch]);

            let epoch = db.get_event(epoch).await.unwrap().unwrap();
            assert_eq!(epoch.event_type, "epoch");
            assert_eq!(epoch.title, "Compressed 2 events (older than 14 days)");
            let summary = epoch.summary.unwrap();
            assert!(
                summary.starts_with("Auth hardening sprint\n\nCompressed 2 event(s):\n"),
                "{summary}"
            );
            // Oldest first, with type, title, tool and branch.
            let login = summary.find("[bug_fix] Fix login race (claude-code, main)");
            let token = summary.find("[bug_fix] Fix token refresh (claude-code)");
            assert!(
                login.is_some() && token.is_some() && login < token,
                "{summary}"
            );
            assert!(!summary.contains("Interactive TUI compression"));
        }

        #[tokio::test]
        async fn without_a_note_the_summary_is_the_digest() {
            let db = test_db().await;
            old(&db, "Old work", 30, None).await;
            let preview = db.preview_compress(14).await.unwrap();
            // A blank note counts as none.
            let outcome = db.compress_previewed(&preview, Some("  ")).await.unwrap();
            let epoch = db
                .get_event(outcome.epoch_event_id.unwrap())
                .await
                .unwrap()
                .unwrap();
            let summary = epoch.summary.unwrap();
            assert!(
                summary.starts_with("Compressed 1 event(s):\n- "),
                "{summary}"
            );
            assert!(summary.contains("Old work"), "{summary}");
        }

        #[tokio::test]
        async fn confirmed_compress_refuses_if_the_selection_changed() {
            let db = test_db().await;
            let a = old(&db, "a", 30, None).await;
            let b = old(&db, "b", 30, None).await;

            // An old event arrives (e.g. an import) after the preview.
            let preview = db.preview_compress(14).await.unwrap();
            let late = old(&db, "imported", 30, None).await;
            let err = db.compress_previewed(&preview, None).await.unwrap_err();
            assert_eq!(
                err.downcast_ref(),
                Some(&CompressError::SelectionChanged {
                    previewed: 2,
                    now: 3
                })
            );
            assert_eq!(ids(&db).await, vec![a, b, late]);

            // A previewed event is deleted, and another takes its place: the
            // count is the same, the selection is not.
            let preview = db.preview_compress(14).await.unwrap();
            assert!(db.delete_event(a).await.unwrap());
            let swapped = old(&db, "swapped in", 30, None).await;
            let err = db.compress_previewed(&preview, None).await.unwrap_err();
            assert!(matches!(
                err.downcast_ref(),
                Some(CompressError::SelectionChanged {
                    previewed: 3,
                    now: 3
                })
            ));
            assert_eq!(ids(&db).await, vec![b, late, swapped]);

            // A fresh preview goes through.
            let preview = db.preview_compress(14).await.unwrap();
            let outcome = db.compress_previewed(&preview, None).await.unwrap();
            assert_eq!(outcome.compressed_events, 3);
        }

        #[tokio::test]
        async fn blank_summaries_are_refused_and_nothing_is_compressed() {
            let db = test_db().await;
            let a = old(&db, "a", 30, None).await;
            for blank in ["", "  \n "] {
                let err = db.compress_events(14, blank).await.unwrap_err();
                assert_eq!(err.downcast_ref(), Some(&CompressError::EmptySummary));
            }
            assert_eq!(ids(&db).await, vec![a]);
        }

        #[tokio::test]
        async fn too_large_a_window_is_refused() {
            let db = test_db().await;
            old(&db, "a", 30, None).await;
            let err = db
                .compress_events(MAX_COMPRESS_DAYS + 1, "s")
                .await
                .unwrap_err();
            assert!(matches!(
                err.downcast_ref(),
                Some(CompressError::InvalidWindow { .. })
            ));
            assert!(db.preview_compress(u32::MAX).await.is_err());
            assert_eq!(db.get_all_events().await.unwrap().len(), 1);
        }

        #[tokio::test]
        async fn nothing_old_enough_compresses_nothing() {
            let db = test_db().await;
            let recent = old(&db, "recent", 1, None).await;
            let preview = db.preview_compress(14).await.unwrap();
            assert_eq!(preview.event_count(), 0);
            assert_eq!(preview.time_range(), None);
            let outcome = db.compress_previewed(&preview, Some("note")).await.unwrap();
            assert_eq!(outcome.compressed_events, 0);
            assert_eq!(outcome.epoch_event_id, None);
            assert_eq!(ids(&db).await, vec![recent]);
        }

        #[tokio::test]
        async fn epochs_are_never_compressed_again() {
            let db = test_db().await;
            old(&db, "a", 30, None).await;
            let first = db.compress_events(14, "first").await.unwrap();
            let first_epoch = first.epoch_event_id.unwrap();
            // Make the epoch itself old.
            db.conn
                .execute(
                    "UPDATE events SET timestamp = ?1 WHERE id = ?2",
                    libsql::params![
                        (chrono::Utc::now() - chrono::Duration::days(60)).to_rfc3339(),
                        first_epoch
                    ],
                )
                .await
                .unwrap();
            let again = db.compress_events(14, "second").await.unwrap();
            assert_eq!(again.compressed_events, 0);
            assert!(db.get_event(first_epoch).await.unwrap().is_some());
        }

        #[tokio::test]
        async fn survivors_whose_parent_was_compressed_are_relinked() {
            let db = test_db().await;
            let parent = old(&db, "old parent", 30, None).await;
            let child = db
                .insert_event(&sample_event("cli", "note", "new child").with_parent(Some(parent)))
                .await
                .unwrap();
            db.compress_events(14, "old work").await.unwrap();
            let child = db.get_event(child).await.unwrap().unwrap();
            assert_eq!(child.parent_event_id, None, "no dangling parent");
        }

        async fn epoch_summary(db: &Db, outcome: &crate::CompressOutcome) -> String {
            db.get_event(outcome.epoch_event_id.unwrap())
                .await
                .unwrap()
                .unwrap()
                .summary
                .unwrap()
        }

        /// Review of #55, P2: a long summary used to be cut mid-line, losing
        /// the digest (or, past the limit, the caller's own text).
        #[tokio::test]
        async fn long_summaries_keep_the_digest_and_its_more_line() {
            let long_title = "x".repeat(400);
            for note_len in [0, 2_000, MAX_COMPRESS_SUMMARY] {
                let db = test_db().await;
                for i in 0..60 {
                    old(&db, &format!("{i} {long_title}"), 30, None).await;
                }
                let note = "n".repeat(note_len);
                let outcome = if note.is_empty() {
                    let preview = db.preview_compress(14).await.unwrap();
                    db.compress_previewed(&preview, None).await.unwrap()
                } else {
                    db.compress_events(14, &note).await.unwrap()
                };
                assert_eq!(outcome.compressed_events, 60);
                let summary = epoch_summary(&db, &outcome).await;
                assert!(
                    summary.len() <= MAX_SUMMARY_LEN,
                    "{note_len}: {}",
                    summary.len()
                );
                assert!(summary.starts_with(&note), "the caller's text is whole");
                assert!(
                    summary.contains("Compressed 60 event(s):\n- "),
                    "{note_len}"
                );
                assert!(
                    summary.ends_with("more (the backup taken before compressing has them all)"),
                    "{note_len}: ...{}",
                    &summary[summary.len().saturating_sub(80)..]
                );
                // No line is cut in half.
                for line in summary.lines().filter(|l| l.starts_with("- ")) {
                    assert!(line.ends_with("(claude-code)"), "{line}");
                }
            }
        }

        #[tokio::test]
        async fn summaries_over_the_cap_are_refused() {
            let db = test_db().await;
            let a = old(&db, "a", 30, None).await;
            let too_long = "n".repeat(MAX_COMPRESS_SUMMARY + 1);
            let err = db.compress_events(14, &too_long).await.unwrap_err();
            assert!(matches!(
                err.downcast_ref(),
                Some(CompressError::SummaryTooLong { .. })
            ));
            let preview = db.preview_compress(14).await.unwrap();
            assert!(
                db.compress_previewed(&preview, Some(&too_long))
                    .await
                    .is_err()
            );
            assert_eq!(ids(&db).await, vec![a]);
        }

        /// Dates are UTC whatever offset an event was stored with, and a
        /// title with line breaks stays on one line.
        #[tokio::test]
        async fn digest_dates_are_utc_and_one_line_per_event() {
            let db = test_db().await;
            let id = old(&db, "Line one\nline two", 30, None).await;
            // 20:40 UTC, stored as 01:40 the next day at +05:00.
            let utc = (chrono::Utc::now() - chrono::Duration::days(30))
                .date_naive()
                .and_hms_opt(20, 40, 0)
                .unwrap();
            let local = (utc + chrono::Duration::hours(5)).format("%Y-%m-%dT%H:%M:%S+05:00");
            db.conn
                .execute(
                    "UPDATE events SET timestamp = ?1 WHERE id = ?2",
                    libsql::params![local.to_string(), id],
                )
                .await
                .unwrap();

            let preview = db.preview_compress(14).await.unwrap();
            let day = utc.format("%Y-%m-%d").to_string();
            assert_eq!(preview.time_range().unwrap().0, format!("{day} 20:40:00"));
            let outcome = db.compress_previewed(&preview, None).await.unwrap();
            let summary = epoch_summary(&db, &outcome).await;
            assert!(
                summary.contains(&format!(
                    "- {day} [bug_fix] Line one line two (claude-code)"
                )),
                "{summary}"
            );
        }

        /// In-memory databases have no backups, and the outcome says so,
        /// so callers do not claim one was taken.
        #[tokio::test]
        async fn the_outcome_says_whether_a_backup_was_taken() {
            let db = test_db().await;
            old(&db, "a", 30, None).await;
            let outcome = db.compress_events(14, "s").await.unwrap();
            assert_eq!(outcome.backup, None);
        }
    }
}

mod timeline_reads {
    use crate::Db;
    use traz_core::Event;

    #[tokio::test]
    async fn newest_of_lists_some_and_counts_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let mut ids = Vec::new();
        for i in 1..=5 {
            let title = format!("event {i}");
            let event = Event::new("cli".into(), "note".into(), title, None, None, None);
            ids.push(db.insert_event(&event).await.unwrap());
        }
        let titles =
            |events: Vec<Event>| -> Vec<String> { events.into_iter().map(|e| e.title).collect() };

        let (events, more) = db.newest_of(&ids, 2).await.unwrap();
        assert_eq!(titles(events), ["event 5", "event 4"]);
        assert_eq!(more.unwrap(), "… and 3 more (#1 to #3)");
        let (events, more) = db.newest_of(&ids, 4).await.unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(more.unwrap(), "… and 1 more (#1)");
        for max in [5, 6, usize::MAX] {
            let (events, more) = db.newest_of(&ids, max).await.unwrap();
            assert_eq!((events.len(), more), (5, None));
        }
        assert_eq!(db.newest_of(&[], 5).await.unwrap().1, None);

        // One of them is deleted before it can be shown.
        assert!(db.delete_event(5).await.unwrap());
        let (events, _) = db.newest_of(&ids, 2).await.unwrap();
        assert_eq!(titles(events), ["event 4"]);
    }

    #[tokio::test]
    async fn a_question_finds_what_it_is_about() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        for title in [
            "Keep sessions in Redis",
            "Logout clears the cookie",
            "Add a dark mode",
        ] {
            let event = Event::new("cli".into(), "note".into(), title.into(), None, None, None);
            db.insert_event(&event).await.unwrap();
        }
        let ask = async |question: &str| -> Vec<String> {
            let events = db.ask(question, 8).await.unwrap();
            events.into_iter().map(|e| e.title).collect()
        };
        for (question, title) in [
            ("redis", "Keep sessions in Redis"),
            (
                "Why did we keep the sessions in Redis?",
                "Keep sessions in Redis",
            ),
            // Nothing has all of these words.
            ("where is the cookie banner", "Logout clears the cookie"),
            ("DARK MODE?!", "Add a dark mode"),
        ] {
            assert_eq!(ask(question).await, [title], "{question}");
        }
        for nothing in ["", "???", "postgres", "what is it about?", "\" * -"] {
            assert!(ask(nothing).await.is_empty(), "{nothing}");
        }
        db.insert_event(&Event::new(
            "cli".into(),
            "note".into(),
            "The cookie of the shop".into(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();
        assert_eq!(ask("cookie").await.len(), 2);
        // That something is "of" something says nothing.
        assert!(ask("what is the price of postgres").await.is_empty());
        assert_eq!(db.ask("cookie", 1).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn headlines_hold_what_it_takes_to_count_events() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        assert_eq!(db.headlines().await.unwrap(), []);
        assert!(db.events_with(&[1]).await.unwrap().is_empty());
        let now = chrono::Utc::now();
        // Written in another order than they happened.
        for (kind, title, hours) in [
            ("feature", "b", 2),
            ("commit", "c", 1),
            ("decision", "a", 3),
        ] {
            let at = Some(now - chrono::Duration::hours(hours));
            let event = Event::new("git".into(), kind.into(), title.into(), None, None, at);
            db.insert_event(&event).await.unwrap();
        }
        let headlines = db.headlines().await.unwrap();
        let short: Vec<_> = headlines
            .iter()
            .map(|h| {
                (
                    h.id,
                    h.tool.as_str(),
                    h.event_type.as_str(),
                    h.title.as_str(),
                )
            })
            .collect();
        let expected = [
            (3, "git", "decision", "a"),
            (1, "git", "feature", "b"),
            (2, "git", "commit", "c"),
        ];
        assert_eq!(short, expected);
        let hours = headlines.iter().map(|h| (now - h.timestamp).num_hours());
        assert_eq!(hours.collect::<Vec<_>>(), [3, 2, 1]);

        // The whole events behind some of them, the newest first.
        let events = db.events_with(&[3, 2, 99]).await.unwrap();
        let titles: Vec<_> = events.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["c", "a"]);
        assert!(db.events_with(&[]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn latest_events_has_no_cap_and_a_stable_order() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let at = chrono::Utc::now() - chrono::Duration::hours(1);
        for i in 0..1_005 {
            let mut e = traz_core::Event::new(
                "cli".into(),
                "note".into(),
                format!("e{i}"),
                None,
                None,
                None,
            );
            // Many share a timestamp, so order must not depend on it alone.
            e.timestamp = at + chrono::Duration::seconds(i / 10);
            db.insert_event(&e).await.unwrap();
        }
        let all = db.get_latest_events(2_000).await.unwrap();
        assert_eq!(
            all.len(),
            1_005,
            "more than the 1000 cap of get_recent_events"
        );
        let first = db.get_latest_events(100).await.unwrap();
        let ids = |v: &[traz_core::Event]| v.iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(
            ids(&first),
            ids(&all[..100]),
            "a longer page starts with the shorter one"
        );
        assert_eq!(all[0].title, "e1004");
        drop(db);
    }

    #[tokio::test]
    async fn commits_are_found_by_full_or_legacy_short_hash() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let commit = |meta: serde_json::Value| {
            traz_core::Event::new("git".into(), "commit".into(), "c".into(), None, None, None)
                .with_metadata(meta)
        };
        let new = db
            .insert_event(&commit(
                serde_json::json!({"commit": "abc123full", "commit_hash": "abc123f"}),
            ))
            .await
            .unwrap();
        let old = db
            .insert_event(&commit(serde_json::json!({"commit_hash": "def4567"})))
            .await
            .unwrap();
        // A non-commit event that mentions a hash is not a match.
        let mut note =
            traz_core::Event::new("cli".into(), "note".into(), "n".into(), None, None, None);
        note = note.with_metadata(serde_json::json!({"commit_hash": "9999999"}));
        db.insert_event(&note).await.unwrap();

        assert_eq!(db.find_commit_event("abc123full").await.unwrap(), Some(new));
        // An older event with a 7-character hash still matches after git
        // starts printing longer short hashes.
        assert_eq!(
            db.find_commit_event("def4567fullhash").await.unwrap(),
            Some(old)
        );
        assert_eq!(db.find_commit_event("def4560fullhash").await.unwrap(), None);
        assert_eq!(db.find_commit_event("9999999full").await.unwrap(), None);
        assert_eq!(db.find_commit_event("").await.unwrap(), None);
        drop(db);
    }

    #[tokio::test]
    async fn recorded_commits_are_listed_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let mut age = 0;
        let mut event = |kind: &str, meta: Option<serde_json::Value>| {
            let mut event =
                traz_core::Event::new("git".into(), kind.into(), "c".into(), None, None, None);
            // Pulled commits are recorded in any order: it is the order in
            // which they came that counts, not their age.
            age += 1;
            event.timestamp -= chrono::Duration::days(age);
            event.metadata = meta;
            event
        };
        for meta in [
            Some(serde_json::json!({"commit": "abc123full", "commit_hash": "abc123f"})),
            Some(serde_json::json!({"commit_hash": "def4567"})),
            None,
            Some(serde_json::json!({"commit": 1234567})),
            Some(serde_json::json!({"commit": "abc"})),
            Some(serde_json::json!({"commit": "987654full"})),
        ] {
            db.insert_event(&event("commit", meta)).await.unwrap();
        }
        let other = event("note", Some(serde_json::json!({"commit": "7777777full"})));
        db.insert_event(&other).await.unwrap();

        let commits = db.recorded_commits(10).await.unwrap();
        assert_eq!(commits, ["987654full", "def4567", "abc123full"]);
        assert_eq!(db.recorded_commits(1).await.unwrap(), commits[..1]);
        drop(db);
    }

    #[tokio::test]
    async fn data_version_changes_when_another_connection_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("traz.db");
        let viewer = Db::open(&path).await.unwrap();
        let writer = Db::open(&path).await.unwrap();
        let before = viewer.data_version().await.unwrap();
        assert_eq!(
            viewer.data_version().await.unwrap(),
            before,
            "stable while idle"
        );

        let e = traz_core::Event::new(
            "cursor".into(),
            "feature".into(),
            "x".into(),
            None,
            None,
            None,
        );
        writer.insert_event(&e).await.unwrap();
        assert_ne!(viewer.data_version().await.unwrap(), before);
        drop((viewer, writer));
    }
}
