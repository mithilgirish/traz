# Performance

How long traz takes, measured on the program itself: each number is the time that a person or an AI tool waits for it. Measured on December 27, 2026, with the code of v0.1.2 shortly before its release.

## In short

With 10,000 events in the memory, on the [machines below](#the-machines):

- **An AI tool gets its search results in 11 to 33 ms**, and in 39 to 66 ms with the search by meaning turned on.
- **`traz search` in a terminal takes 25 to 62 ms.** With the search by meaning it takes 0.17 to 0.32 s, because each command loads the model anew.
- **traz starts in 5 to 16 ms.**

## Results

Each cell is the median, and then the 95th percentile (p95): 95 of 100 runs were at least as fast as that.

| | Linux | macOS | Windows |
|---|---|---|---|
| **Command line** | | | |
| Start (`traz --version`) | 4.5 / 5.3 ms | 10.7 / 14.1 ms | 16.3 / 17.0 ms |
| `traz recent` | 11.5 / 14.3 ms | 13.0 / 20.3 ms | 29.0 / 33.9 ms |
| `traz search`, words only | 24.9 / 26.3 ms | 29.8 / 38.9 ms | 62.0 / 64.8 ms |
| `traz search`, words and meaning | 315 / 321 ms | 171 / 235 ms | 292 / 299 ms |
| **AI tools (MCP)** | | | |
| `traz_search`, words only | 11.2 / 12.2 ms | 26.9 / 37.8 ms | 32.9 / 35.6 ms |
| `traz_search`, words and meaning | 38.5 / 40.1 ms | 53.2 / 77.5 ms | 66.2 / 68.3 ms |
| **Embeddings** | | | |
| `traz backfill-embeddings`, 500 events | 4.1 / 4.3 s | 5.4 / 7.4 s | 3.9 / 4.1 s |
| The same as events per second (median) | 122 | 92 | 128 |

## Why the two are apart

A command starts, does one thing and ends. If the search by meaning is on (`traz init --with-embeddings`), every `traz search` has to load the model first, and that takes most of its time.

An AI tool starts `traz mcp` once and keeps it running. It loads the model for the first search by meaning, and all later ones are fast. The first one is not in these numbers.

## The machines

GitHub's standard runners, which are virtual machines:

| | Processor | Threads | Memory |
|---|---|---|---|
| Linux | AMD EPYC 7763 | 4 | 16 GB |
| macOS | Apple M1 (virtual) | 3 | 7 GB |
| Windows | AMD EPYC 9V74 | 4 | 16 GB |

The model uses half of the threads, so that the computer stays usable. That is two of them here, and more on most laptops.

These machines are shared, and GitHub can give a run another processor, so your numbers will differ. In three runs on the same day:

- **Linux:** the medians of the searches differed by at most 8% with the same processor. With a newer one, they were up to 23% shorter.
- **Windows:** with a newer processor, the searches took up to 29% less time, and the embeddings nearly half.
- **macOS:** the medians differed by up to a half, with the same processor. Take them as a rough size.

So don't use the table to compare the three systems.

## How it is measured

- The memory has 10,000 made-up events with titles, summaries and files, on several branches. The search runs on `main`, which has half of them.
- 16 different searches take turns. Each command runs 100 times, each MCP search 500 times, and the backfill 20 times, each time with a new memory. One run before that does not count, because it fills caches.
- traz is built like the released one.
- For the search by meaning, all events have real embeddings.

To measure it yourself, in a clone of the repository:

```bash
cargo bench -p traz --bench performance --profile dist
```

The part with embeddings needs the model (`traz init --with-embeddings`) and is skipped without it. The [Performance workflow](https://github.com/mithilgirish/traz/actions/workflows/performance.yml) runs the same on all three systems.
