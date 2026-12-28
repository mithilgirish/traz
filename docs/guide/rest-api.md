# The REST API

For tools and scripts that don't speak [MCP](../MCP_INTEGRATION.md).

`traz serve` listens on `127.0.0.1` only (port 4000, or the one from `traz serve --port`, `TRAZ_PORT` or `api_port`). Every route except `/health` needs the token traz creates in `api-token` next to the database:

```bash
curl -H "Authorization: Bearer $(cat .traz/api-token)" http://127.0.0.1:4000/events
```

`/events`, `/search` and `/context` all take `tool`, `agent_id`, `event_type`, `since` and `until`, and return only the events that match. `/search` also needs `search`, the words to look for:

```bash
curl -H "Authorization: Bearer $(cat .traz/api-token)" "http://127.0.0.1:4000/context?tool=claude-code&agent_id=planner"
```

`DELETE /events/<id>` deletes one event, after a backup, and answers 404 if there is no such event. No other route deletes anything, so the API has no bulk delete to preview or confirm.
