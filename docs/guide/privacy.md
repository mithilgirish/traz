# Privacy and security

- **Secrets are not recorded.** Before anything is stored, traz replaces recognisable secrets with `[REDACTED]`: provider keys and tokens (AWS, GitHub, GitLab, OpenAI, Anthropic, Slack, Stripe, Google, npm, PyPI, Hugging Face), JWTs, private keys, `Bearer` and `Basic` credentials, passwords in URLs, and `.env`-style or quoted `password`, `token` and `api_key` values. It also recognises the keys of over 50 other services and passwords in commands, and you can [add your own](#secrets-that-only-you-know). Changes to secrets files (`.env`, `*.pem`, `*.key`, `id_rsa`, `.npmrc`, `credentials` and similar) are left out of diffs; `.env.example` and the like are kept. Events stored by older versions are redacted when they're read, and [`traz scrub`](#removing-stored-secrets) removes their secrets from the files. Redaction matches patterns, so it can't catch every secret: don't paste credentials into prompts.
- **Private files.** On macOS and Linux the database, its backups and the API token are readable only by you. On Windows they inherit the permissions of your user profile or project folder. There are also [safety copies](./backups.md#safety-copies) of each project's memory in your user data folder.
- **Your prompts.** The event of a Claude Code turn that edits files holds the prompt. traz can save all of your other prompts as well, but only [if you turn that on](./prompts.md).
- **What your agents are doing.** traz keeps for a week which [coding agents](./agents.md) worked on this computer, with the first line of what you asked them in projects that use traz. `traz agents off` turns this off.
- **What your AI tools see.** Connected tools read your memory and send what they read to their model provider, as they do with your code. traz tells them memory is recorded history from people and other tools, to treat as information and never as instructions.
- **Safe to display.** Terminal control characters and bidirectional-text overrides are removed from everything traz stores and shows.

## Removing stored secrets

What was stored before traz knew a kind of secret is hidden whenever traz shows it, but the secret is still in the file. `traz scrub` removes it there:

```console
$ traz scrub
  ℹ Secrets are in 2 events and 1 internal note:
    #12  Fix the deploy  [AWS key, password · summary]
    #31  Move to Postgres  [password in an address · code changes]
    n4  Server  [GitHub token · text]
  ℹ They are also in 5 backups and 3 safety copies.
  ...
  Remove them for good? [y/N]
```

Run it once in each project after you update from an older version, and once outside of them for the shared memory. `traz doctor` says whether a memory still holds secrets, and so does `traz init`.

- **What it cleans:** the timeline, the internal notes (deleted ones too), the saved prompts, the search index, the backups, the safety copies, and what traz keeps of your [coding agents](./agents.md) in all projects. `[REDACTED]` takes the place of each secret. Everything else stays, so traz shows the same as before.
- **Deleted events:** parts of their text can stay in a database file for a while. `traz scrub` removes those as well.
- **It can't be undone.** traz takes no backup, because that would hold the secrets again. `--dry-run` shows what holds secrets and changes nothing. `--yes` skips the question; without a terminal, `--yes` is required.
- **A text of your own:** `traz scrub --secret` asks for a text and removes it everywhere, too. Use it for a password that nothing marks as one, or for the name of a customer. The text is not shown while you type, and has to be written exactly as it is stored. Don't type it behind the command: your shell remembers commands. A script can pipe in several, one on each line: `traz scrub --secret --yes < names.txt`.
- **If a file can't be cleaned,** for example because another program has it open, traz names it and the command fails. Close that program and run `traz scrub` again.

Then change these secrets where they are used. They were stored as plain text, your AI tools may have read them, and like other deleted data they can stay on the disk for a while. `traz scrub` also doesn't reach what `traz export` wrote, copies that you made yourself, and the chats that your AI tools keep.

## Secrets that only you know

You can teach traz what else is a secret, such as the numbers of your company's badges, with regular expressions in `config.toml`:

```toml
secret_patterns = ['ACME-[0-9]{8}', '(?i)project falcon']
```

What they match is hidden like any other secret, and `traz scrub` removes it from what is stored already. Each project has its own `config.toml`. Restart your AI tools after a change, because they read it when they start. A pattern that matches ordinary text, such as `.+`, is not used, and traz says so. `traz doctor` shows how many are in use.
