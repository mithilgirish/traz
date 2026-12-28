# Troubleshooting

```bash
traz doctor
```

It changes no settings, and says what to do about what it finds. All of that is in a list at the end, and the exit code is 1 if traz doesn't work.

Errors about the memory also say what to do:

| What it says | What to do |
|---|---|
| `database is locked` | Another program is writing to the memory and did not finish within 5 seconds. traz names the programs that have it open, with their process IDs. Try again, and close the one that hangs. |
| `attempt to write a readonly database` | You may read the file, but not change it. Check the permissions of the file and of its folder. |
| `database or disk is full` | Free some room on the disk. |
| `file is not a database`, `database disk image is malformed` | The file is damaged. Move `traz.db`, `traz.db-wal` and `traz.db-shm` to another folder. Then bring back a [backup](./backups.md#backups-and-restoring) with `traz restore`, or run `traz init` in the project, which offers the latest [safety copy](./backups.md#safety-copies). |

If traz looks wrong in your terminal, look at “Terminal” in `traz doctor`, and see [Colours, symbols and links](./settings.md#colours-symbols-and-links).

If an AI tool doesn't know traz, look at “AI Tools on This Computer” in `traz doctor`:

| What it says | What to do |
|---|---|
| Connected | Nothing. If the tool still doesn't see traz, restart it. |
| Connected, but not to the traz that runs now | The tool starts another copy of traz, maybe an older one. `traz setup <tool>` changes that. If the command is in a file of the project, traz names the file: set the command there to `traz`. |
| Starts a file which is not there | traz was moved or removed. The way to repair it is the same as above. |
| Switched off in the tool | Turn it on in the settings of the tool. |
| Not connected | `traz setup <tool>` connects it. |
