# Benchmark: Paper-RS and Paper

Runs both servers one after another on this computer, with the same seed, settings and
simulated players, and prints one line of JSON per run. Linux only (it reads `/proc`).

```bash
cargo build --release                                              # the server, in the repository's root
cargo build --release --manifest-path tools/benchmark/bot/Cargo.toml   # the simulated players
python3 tools/benchmark/run.py --accept-eula                       # about 12 minutes
```

`--plugins <folder>` runs the jars of a folder on both servers (build `plugin-host/` first).
`run.py --help` lists the rest. Java 25 is expected in
`/usr/lib/jvm/java-25-openjdk-amd64`; set `BENCH_JAVA` to use another. Paper 26.3 build 278 is
downloaded on the first run. Servers and worlds are kept in `work/`, which is not in git.
If `cc` is not a C compiler on your system, put `CC=/usr/bin/gcc` before `cargo`.

| Field | What |
| --- | --- |
| `start_new`, `start_old` | seconds until "Done", with a new world and an existing one |
| `gen`, `gen2` | 8 players sent to new terrain 1600 blocks apart, on a server just started and again after: `rate` is chunks received a second |
| `A` | 20 players flying in circles |
| `B` | the same with 1000 chickens |
| `mspt`, `cpu`, `rss` | mean tick of the last 10 s in ms, percent of one core, memory in MB with child processes (`procs`: each process, the plugin host second) |

## Results of 2026-12-27

Ryzen 7 5800X, WSL2, Java 25, Paper with `-Xmx4G`. Means of two runs each, three for starting
with a new world and for generation without plugins. Plugins: EssentialsX 2.22.0, LuckPerms
5.5.95, Vault 1.7.3 and WorldEdit 7.4.6. Raw data is in `results/`.

| | Paper | Paper-RS | Paper, plugins | Paper-RS, plugins |
| --- | ---: | ---: | ---: | ---: |
| Start, new world | 8.7 s | 1.1 s | 12.2 s | 5.2 s |
| Start, existing world | 7.2 s | 0.8 s | 10.6 s | 5.0 s |
| Tick, 20 players | 14.4 ms | 6.4 ms | 14.4 ms | 8.7 ms |
| Tick, and 1000 chickens | 21.7 ms | 7.3 ms | 22.8 ms | 10.8 ms |
| Memory, and 1000 chickens | 2518 MB | 804 MB | 2955 MB | 1336 MB |
| Generation, warmed up | 161/s | 330/s | 151/s | 323/s |

### After the fixes of the same day

At `31cf24444`, means of two runs each, files `results/*-after-fixes.jsonl`:

| | Paper | Paper-RS | Paper, plugins | Paper-RS, plugins |
| --- | ---: | ---: | ---: | ---: |
| Start, new world | 9.7 s | 1.1 s | 14.2 s | 6.6 s |
| Start, existing world | 8.3 s | 0.8 s | 11.8 s | 5.2 s |
| Tick, 20 players | 14.8 ms | 7.1 ms | 17.8 and 45.1 ms | 9.5 ms |
| Tick, and 1000 chickens | 23.1 ms | 9.2 ms | 25.6 ms | 11.7 ms |
| Memory, and 1000 chickens | 2623 MB | 798 MB | 3055 MB | 1294 MB |
| Generation, warmed up | 147/s | 337/s | 142/s | 330/s |

Do not compare the two tables with each other: the computer was slower the second time. The
versions from before (`564cf5992`) and after the fixes, measured in turns (old, new, new, old;
shorter runs), had 9.0 and 8.5 ms with 20 players, 11.4 and 10.2 ms with chickens. Why one
Paper run had 45.1 ms is not known.

What to keep in mind:

* Paper-RS does not have all of vanilla's mechanics yet, so it does less work in a tick.
* With the same `view-distance=10` Paper-RS sends 385 chunks to a player and Paper 473
  (`ChunkView::contains` in `server/player.rs` has a margin of one chunk, Paper of two), so
  Paper has 23% more chunks to keep per player in the tick, CPU and memory rows.
* Paper-RS's `/mspt` leaves out what its main thread does between ticks: players' packets,
  finished chunks, calls from plugins. What Paper counts was not checked, so compare `cpu` too:
  with plugins and 20 players it was 85% of a core for Paper-RS and 90% for Paper.
* Paper uses only some threads for chunks by default. With 16 (`paper16`, one run) it generated
  318 chunks a second once warmed up.
* Paper's limits on loading and sending chunks and on joining are turned off.
* The players only fly: they run no plugin commands.
* The players run on the same computer as the server.
