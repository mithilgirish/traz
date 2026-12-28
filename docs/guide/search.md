# Search

Find a fix, a decision or a file again, by its words or by what it means.

## Search the timeline

```bash
traz search "JWT token refresh"
traz search "auth middleware" --tool claude-code --tag security
traz search "cache" --since 1w
```

Search is full-text (SQLite FTS5) over titles, summaries, tools, types and file names, and stemmed, so "concurrency" also finds "concurrent". It looks at the current branch, the branches it came from, and the main one.

Your AI tools search the same timeline with [`traz_search`](../MCP_INTEGRATION.md#tools), and in `traz tui` you press `/`. [Performance](../PERFORMANCE.md) says how long a search takes.

## Search by meaning

To also find events by meaning, enable the local embedding model once (about 90 MB, downloaded once):

```bash
traz init --with-embeddings
```

Everything still happens on your computer, also when your agents search.

A search for "too many clients on the database" can then find an event titled "Limit the connections to Postgres". Events recorded before you enabled it need their vectors generated:

```bash
traz backfill-embeddings
```

Saving an event does not wait for the model. The event is found by its words at once, and by meaning a little later: the MCP server or `traz serve` makes its vector within about two minutes, and a search makes those of the 16 newest events that have none before it looks. So you need `traz backfill-embeddings` only if you want all of them right now. It shows how far it is, and you can stop it with `Ctrl+C` and go on later. `traz import` does the same after it has saved the events.

`traz init --with-embeddings` and `traz doctor` say how many events still have no vector. The model uses half of your processor's threads. It is in `traz/models` in your user data folder, or in the folder that `HF_HOME` names.
