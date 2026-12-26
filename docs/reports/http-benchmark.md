# HTTP server benchmark

**Date:** 2026-12-23  
**What:** `App.serve` under `super run` (the bytecode VM), Super 0.1.0, plain HTTP and HTTPS, one worker and eight. A server built with `super build` is several times faster: see [Native binaries](#native-binaries).

## In short

| Question | Answer on this machine |
|---|---|
| How many clients can be connected at once? | 100,000 keep-alive connections were open at the same time, and every one was served twice, with one worker, with and without TLS. No higher number was tried. The default limit is 10,000 per worker (`ServeConfig.connection_limit`) |
| How fast is one request? | 0.14 ms median, 0.19 ms at p99, one client at a time |
| How many requests per second? | About 6,900 with one worker and 49,000 with eight, for a route that answers `pong` |
| What does TLS cost? | Almost no throughput once connected; about 8 KB more memory per connection |
| Do slow clients hurt others? | No difference was measurable with 1,000 clients sending a header byte by byte and 200 that never read their response |

The limit is the VM: a request costs about 0.14 ms of one core, whatever the number of connections. When requests arrive faster than that, they queue and latency grows with the queue.

## Setup

| | |
|---|---|
| CPU | AMD Ryzen 9 9950X, 16 cores, 32 threads |
| System | Linux 7.4.0 (CachyOS), `net.core.somaxconn` 4096, `ulimit -n` raised to the hard limit |
| Network | Loopback. The load generator runs on the same machine and competes for the CPU |
| Other load | The machine was not idle: load average 5 to 20 during the run, server and generator included |
| Version | Measured just before the task scheduler was replaced. Afterwards the two versions were run in turn on the same machine, five times each, and did not differ beyond the noise |
| Request | `GET /ping`, 4 byte body, keep-alive |
| TLS | TLS 1.3, ECDSA P-256 certificate |

Run it with:

```sh
scripts/bench_http.sh                                     # everything, about 9 minutes
HOLD="10000 20000 50000 100000" scripts/bench_http.sh     # as below
```

The generator is `crates/super-host/examples/http_load.rs`. It is a development tool and not part of the `super` program.

**How to read the numbers.** In the rows "as fast as possible" each connection sends its next request when the last one is answered, so latency mostly shows how many clients are waiting in line. In the rows "fixed", requests are due at fixed times and latency counts from the time a request was *due*, even if the generator could not send it because the connection was still busy; delays are not hidden. The generator wakes up once per millisecond in that mode, which adds up to 1 ms: compare fixed rows with each other, not with the first row of a group.

## Latency and throughput

| Setup | Test | Requests/s | p50 ms | p90 ms | p99 ms | p99.9 ms | max ms | failed |
|---|---|--:|--:|--:|--:|--:|--:|--:|
| http, 1 worker | 1 connection, as fast as possible | 6837 | 0.14 | 0.15 | 0.19 | 0.26 | 0.84 | 0 |
| http, 1 worker | 16 connections, as fast as possible | 6956 | 2.29 | 2.32 | 2.43 | 2.75 | 3.20 | 0 |
| http, 1 worker | 64 connections, as fast as possible | 6868 | 9.23 | 9.55 | 10.52 | 11.20 | 11.67 | 0 |
| http, 1 worker | 256 connections, as fast as possible | 6783 | 37.49 | 38.95 | 41.46 | 43.03 | 43.19 | 0 |
| http, 1 worker | 1024 connections, as fast as possible | 6816 | 149.84 | 152.36 | 156.40 | 157.28 | 157.44 | 0 |
| http, 1 worker | 1739 requests/s, fixed (25 % of the best) | 1739 | 0.72 | 1.12 | 1.24 | 1.43 | 2.04 | 0 |
| http, 1 worker | 3478 requests/s, fixed (50 % of the best) | 3478 | 0.71 | 1.12 | 1.26 | 1.39 | 1.96 | 0 |
| http, 1 worker | 5217 requests/s, fixed (75 % of the best) | 5217 | 0.74 | 1.14 | 1.31 | 1.52 | 2.20 | 0 |
| http, 1 worker | 1739 requests/s, fixed, beside 1000 dribbling and 200 non-reading clients | 1739 | 0.71 | 1.11 | 1.21 | 1.29 | 1.91 | 0 |
| https, 1 worker | 1 connection, as fast as possible | 6818 | 0.14 | 0.15 | 0.19 | 0.24 | 1.08 | 0 |
| https, 1 worker | 16 connections, as fast as possible | 6820 | 2.33 | 2.38 | 2.60 | 2.84 | 3.48 | 0 |
| https, 1 worker | 64 connections, as fast as possible | 6687 | 9.49 | 9.86 | 10.73 | 14.16 | 14.52 | 0 |
| https, 1 worker | 256 connections, as fast as possible | 6758 | 37.83 | 38.29 | 39.04 | 42.51 | 42.67 | 0 |
| https, 1 worker | 1024 connections, as fast as possible | 6742 | 151.80 | 152.82 | 155.42 | 160.13 | 160.66 | 0 |
| https, 1 worker | 1705 requests/s, fixed (25 % of the best) | 1705 | 0.72 | 1.12 | 1.22 | 1.29 | 2.71 | 0 |
| https, 1 worker | 3410 requests/s, fixed (50 % of the best) | 3410 | 0.72 | 1.13 | 1.28 | 1.82 | 3.53 | 0 |
| https, 1 worker | 5115 requests/s, fixed (75 % of the best) | 5115 | 0.75 | 1.15 | 1.32 | 1.55 | 1.75 | 0 |
| https, 1 worker | 1705 requests/s, fixed, beside 1000 dribbling and 200 non-reading clients | 1705 | 0.72 | 1.12 | 1.23 | 1.29 | 2.36 | 0 |
| http, 8 workers | 1 connection, as fast as possible | 5696 | 0.15 | 0.22 | 0.39 | 1.29 | 7.12 | 0 |
| http, 8 workers | 16 connections, as fast as possible | 26006 | 0.58 | 1.07 | 1.26 | 1.43 | 2.28 | 0 |
| http, 8 workers | 64 connections, as fast as possible | 49490 | 1.37 | 1.88 | 2.08 | 2.35 | 3.10 | 0 |
| http, 8 workers | 256 connections, as fast as possible | 49330 | 5.21 | 6.28 | 6.95 | 7.50 | 8.90 | 0 |
| http, 8 workers | 1024 connections, as fast as possible | 48961 | 21.34 | 22.75 | 23.88 | 24.96 | 25.90 | 0 |
| http, 8 workers | 12372 requests/s, fixed (25 % of the best) | 12371 | 0.67 | 1.08 | 1.26 | 1.41 | 1.89 | 0 |
| http, 8 workers | 24745 requests/s, fixed (50 % of the best) | 24744 | 0.56 | 1.21 | 1.53 | 1.77 | 2.17 | 0 |
| http, 8 workers | 37117 requests/s, fixed (75 % of the best) | 37108 | 0.59 | 4.73 | 34.68 | 37.87 | 38.99 | 0 |
| http, 8 workers | 12372 requests/s, fixed, beside 1000 dribbling and 200 non-reading clients | 12372 | 0.68 | 1.12 | 1.29 | 1.59 | 3.29 | 0 |
| https, 8 workers | 1 connection, as fast as possible | 5392 | 0.17 | 0.21 | 0.34 | 1.21 | 3.50 | 0 |
| https, 8 workers | 16 connections, as fast as possible | 36600 | 0.51 | 0.70 | 0.98 | 2.09 | 5.86 | 0 |
| https, 8 workers | 64 connections, as fast as possible | 46353 | 1.32 | 2.12 | 2.62 | 3.05 | 6.09 | 0 |
| https, 8 workers | 256 connections, as fast as possible | 48170 | 5.33 | 7.67 | 8.14 | 8.90 | 10.70 | 0 |
| https, 8 workers | 1024 connections, as fast as possible | 46707 | 21.49 | 25.13 | 29.27 | 35.35 | 37.62 | 0 |
| https, 8 workers | 12042 requests/s, fixed (25 % of the best) | 12041 | 0.69 | 1.00 | 1.19 | 1.33 | 3.04 | 0 |
| https, 8 workers | 24085 requests/s, fixed (50 % of the best) | 24084 | 0.58 | 1.22 | 1.60 | 2.62 | 5.90 | 0 |
| https, 8 workers | 36127 requests/s, fixed (75 % of the best) | 35492 | 0.69 | 329.37 | 707.28 | 747.53 | 751.01 | 0 |
| https, 8 workers | 12042 requests/s, fixed, beside 1000 dribbling and 200 non-reading clients | 12041 | 0.69 | 1.07 | 1.27 | 1.42 | 2.76 | 0 |

"Dribbling" clients send one header byte at a time; "non-reading" clients ask for 1 MB and never read it.

## Connections held open

All connections are opened first and stay open. Then each one sends two requests, all at the same time, so latency here shows the queue behind that burst.

| Setup | Connections opened | connected | served twice each | time to open s | Requests/s | p50 ms | p99 ms | failed | server memory MB |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| http, 1 worker | 10000 | 10000 | 10000 | 1.15 | 5072 | 117.25 | 121.82 | 0 | 23 → 27 |
| http, 1 worker | 20000 | 20000 | 20000 | 1.16 | 5795 | 117.52 | 123.06 | 0 | 27 → 31 |
| http, 1 worker | 50000 | 50000 | 50000 | 2.24 | 6312 | 118.24 | 122.30 | 0 | 31 → 43 |
| http, 1 worker | 100000 | 100000 | 100000 | 3.76 | 6511 | 118.31 | 124.37 | 0 | 43 → 65 |
| https, 1 worker | 10000 | 10000 | 10000 | 0.90 | 4992 | 119.82 | 122.16 | 0 | 34 → 105 |
| https, 1 worker | 20000 | 20000 | 20000 | 1.68 | 5715 | 119.88 | 121.58 | 0 | 105 → 184 |
| https, 1 worker | 50000 | 50000 | 50000 | 3.97 | 6192 | 120.34 | 132.13 | 0 | 184 → 420 |
| https, 1 worker | 100000 | 100000 | 100000 | 7.84 | 6262 | 121.12 | 143.18 | 0 | 421 → 816 |
| http, 8 workers | 10000 | 10000 | 10000 | 0.13 | 13642 | 17.44 | 30.76 | 0 | 208 → 212 |
| http, 8 workers | 20000 | 20000 | 20000 | 0.20 | 20335 | 15.33 | 47.06 | 0 | 167 → 171 |
| http, 8 workers | 50000 | 50000 | 50000 | 0.42 | 29470 | 16.24 | 53.14 | 0 | 171 → 171 |
| http, 8 workers | 100000 | 100000 | 100000 | 1.19 | 33983 | 14.58 | 72.31 | 0 | 63 → 84 |
| https, 8 workers | 10000 | 10000 | 10000 | 0.31 | 13714 | 16.85 | 28.55 | 0 | 240 → 311 |
| https, 8 workers | 20000 | 20000 | 20000 | 0.58 | 20849 | 15.55 | 35.65 | 0 | 311 → 390 |
| https, 8 workers | 50000 | 50000 | 50000 | 1.26 | 30265 | 17.59 | 50.64 | 0 | 390 → 627 |
| https, 8 workers | 100000 | 100000 | 100000 | 13.67 | 35929 | 15.59 | 72.80 | 0 | 627 → 1023 |

Memory is the sum over all server processes, before opening and at its highest; pages shared between workers count once for each. It is not always returned to the system right away, so a row can start with memory from the row before.

## Where it falls over

- **Overload.** See [below](#more-load-than-the-server-can-handle).
- **High load with few connections and several workers.** At 75 % of the best rate p99 rose to 35 ms (HTTP) and 707 ms (HTTPS). The system assigns *connections* to workers, not requests, so with 64 connections some of the eight workers get more than their share and are full before the others.
- **Connection limit.** With the default limit, 12,000 clients: 10,000 were served and 2,000 were turned away.
- **One slow handler** delays every other request of its worker, because handlers run one after another. This benchmark's handler does nothing slow.
- **Unexplained:** in an earlier run, 22 of about 290,000 HTTPS requests failed with eight workers and 1,024 connections, while other programs kept the machine very busy (load average up to 164). It did not happen again in 6.4 million further HTTPS requests to eight workers with 1 to 1,024 connections, nor in the run shown here.

## Workers

Eight workers answered 7 times as many requests as one. Workers are processes without shared memory.

## Native binaries

`HTTP_BENCH_SERVER=./my-server scripts/bench_http.sh` measures a native build of `scripts/bench_http_server.sr`. It has the same event loop, HTTPS and workers as `super run`, from the runtime library.

Measured on 2026-12-24, 4 seconds per row, on the same machine while other programs used it heavily (load average 66 to 114 with 32 threads). On an idle machine the numbers are higher; an earlier run at a lower load reached 50,000 requests/s with one worker and 365,000 with eight. Nothing failed in any row.

| Setup | Test | Requests/s | p50 ms | p90 ms | p99 ms | p99.9 ms | max ms | failed |
|---|---|--:|--:|--:|--:|--:|--:|--:|
| http, 1 worker | 1 connection | 19128 | 0.04 | 0.05 | 0.42 | 2.01 | 2.34 | 0 |
| http, 1 worker | 16 connections | 33825 | 0.42 | 0.57 | 1.30 | 2.89 | 4.70 | 0 |
| http, 1 worker | 64 connections | 28674 | 2.14 | 2.63 | 3.77 | 6.96 | 9.99 | 0 |
| http, 1 worker | 256 connections | 27784 | 8.91 | 10.93 | 12.34 | 16.49 | 17.12 | 0 |
| http, 1 worker | 1024 connections | 25903 | 39.36 | 45.63 | 52.52 | 58.82 | 59.65 | 0 |
| https, 1 worker | 1 connection | 20546 | 0.05 | 0.06 | 0.12 | 0.45 | 2.08 | 0 |
| https, 1 worker | 16 connections | 27528 | 0.57 | 0.74 | 1.25 | 2.00 | 3.73 | 0 |
| https, 1 worker | 64 connections | 29314 | 2.18 | 2.80 | 3.49 | 4.14 | 5.19 | 0 |
| https, 1 worker | 256 connections | 20471 | 12.45 | 15.24 | 17.91 | 19.53 | 20.23 | 0 |
| https, 1 worker | 1024 connections | 21162 | 48.61 | 56.52 | 62.16 | 63.52 | 64.11 | 0 |
| http, 8 workers | 1 connection | 26388 | 0.04 | 0.04 | 0.05 | 0.10 | 3.15 | 0 |
| http, 8 workers | 16 connections | 126981 | 0.07 | 0.24 | 0.77 | 2.26 | 11.70 | 0 |
| http, 8 workers | 64 connections | 143647 | 0.28 | 0.91 | 2.70 | 5.14 | 18.91 | 0 |
| http, 8 workers | 256 connections | 159361 | 1.31 | 2.99 | 5.72 | 10.40 | 19.15 | 0 |
| http, 8 workers | 1024 connections | 166324 | 5.53 | 8.69 | 17.60 | 30.40 | 44.18 | 0 |
| https, 8 workers | 1 connection | 22925 | 0.04 | 0.05 | 0.07 | 0.24 | 2.80 | 0 |
| https, 8 workers | 16 connections | 115371 | 0.08 | 0.27 | 0.85 | 2.27 | 13.34 | 0 |
| https, 8 workers | 64 connections | 131141 | 0.31 | 1.01 | 2.86 | 5.44 | 13.26 | 0 |
| https, 8 workers | 256 connections | 149490 | 1.45 | 2.95 | 5.50 | 9.44 | 23.34 | 0 |
| https, 8 workers | 1024 connections | 140943 | 6.67 | 10.53 | 18.94 | 32.29 | 65.65 | 0 |

| Setup | Connections opened | connected | served twice each | time to open s | Requests/s | p50 ms | p99 ms | failed | server memory MB |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| http, 1 worker | 10000 | 10000 | 10000 | 0.11 | 10555 | 30.84 | 48.94 | 0 | 4 → 7 |
| http, 1 worker | 50000 | 50000 | 50000 | 2.42 | 17158 | 35.04 | 55.80 | 0 | 6 → 24 |
| https, 1 worker | 10000 | 10000 | 10000 | 2.12 | 10813 | 31.32 | 41.29 | 0 | 13 → 84 |
| https, 1 worker | 50000 | 50000 | 50000 | 8.88 | 22033 | 25.91 | 34.83 | 0 | 83 → 400 |
| http, 8 workers | 10000 | 10000 | 10000 | 0.17 | 14353 | 5.22 | 90.34 | 0 | 40 → 44 |
| http, 8 workers | 50000 | 50000 | 50000 | 0.36 | 35309 | 5.12 | 79.94 | 0 | 44 → 60 |
| https, 8 workers | 10000 | 10000 | 10000 | 1.33 | 13258 | 7.04 | 70.39 | 0 | 60 → 131 |
| https, 8 workers | 50000 | 50000 | 50000 | 4.31 | 36038 | 4.13 | 88.57 | 0 | 131 → 443 |

A request takes about 30 µs of processor time in the server's own code and 20 µs in the system. A waiting HTTP connection takes about 0.4 KB, and about 6.5 KB with TLS.

## More load than the server can handle

Measured on 2026-12-25 with one worker under `super run`, while other programs kept the machine very busy (load average 34 to 66). `queue_timeout` says how long a request may wait for a handler before it gets a 503 with `Retry-After`; the default is 10 seconds.

| Test | `queue_timeout` | Served/s | p50 ms | p99 ms | max ms | Refused/s | failed |
|---|---|--:|--:|--:|--:|--:|--:|
| 64 connections, as fast as possible | 10 s | 8,289 | 7.9 | 10.3 | 15.5 | 0 | 0 |
| 64 connections, as fast as possible | 250 ms | 9,289 | 6.6 | 9.0 | 10.6 | 0 | 0 |
| 20,000 connections, as fast as possible | 10 s | 9,580 | 2,052 | 2,210 | 2,218 | 0 | 0 |
| 20,000 connections, as fast as possible | 250 ms | 4,099 | 250 | 252 | 262 | 98,700 | 0 |
| 16,000 requests/s, fixed, over 1,000 connections | 10 s | 5,906 | 3,443 | 5,144 | 5,198 | 0 | 0 |
| 16,000 requests/s, fixed, over 1,000 connections | 250 ms | 8,590 | 2,441 | 3,785 | 3,823 | 0 | 0 |

- With 20,000 clients that never pause, everybody waits two seconds. A limit of 250 ms keeps the wait of those that are served at 250 ms, and tells the others at once to come back. Refusing 98,700 requests per second costs about half of the served ones; real clients pause after a 503.
- In the last two rows nothing is refused: with 1,000 connections at most 1,000 requests wait in the server, which takes about 0.1 s. The rest of the latency is requests that the generator could not send yet, because each connection was still busy with an earlier one. The difference between the two rows is noise from the other programs.
- No request got lost and no connection broke.

## Other systems

The server ran with one worker and with one for every processor (at most four), and answered requests with work in the handler for four seconds each, twelve times in a row. The table has the median of the ratio, and the range. *Plain work* is what the same number of threads reach on that machine with arithmetic alone.

| System | Processors | Workers | Ratio | Range | Plain work |
|---|--:|--:|--:|--:|--:|
| Linux x86_64 (the machine above) | 32 | 4 | 3.60 | 3.43–3.77 | 4.0 |
| Windows Server 2025 x86_64 | 4 | 4 | 3.30 | 3.26–3.34 | 3.9 |
| macOS 15 x86_64 | 4 | 4 | 2.89 | 2.40–3.16 | 3.7 |
| macOS 15 ARM64 | 3 | 3 | 2.74 | 2.27–2.83 | 2.9 |

Measured on 2026-12-25. Windows and macOS are virtual machines of GitHub, and the clients run on the same processors as the server. On Windows and macOS, all workers take their clients from one listener; the busiest one had at most a fifth more than the least busy. On Linux ARM64 with 4 processors, single measurements gave 3.5 to 3.7. Latency under load and the number of connections were measured on Linux x86_64 only.

