# LocalClip — measured resource use

Machine: AMD Ryzen 5 7530U with Radeon Graphics, 12 logical CPUs, 15.3 GB RAM. Measured 2026-10-18 22:13. Release build, exe size 2.3 MB.

| History size | Idle private bytes | Idle working set | Popup open (first paint) | While open: private / WS | After close: private / WS | Network sockets |
|---|---|---|---|---|---|---|
| 500 | 7.6 MB | 0.1 MB | 105.6 / 47.3 / 45.9 ms | 14.4 / 20.1 MB | 14.9 / 1.5 MB | 0 TCP / 0 UDP |
| 10000 | 8 MB | 0.3 MB | 125.0 / 59.7 / 63.5 ms | 15.1 / 21.3 MB | 14.9 / 1.7 MB | 0 TCP / 0 UDP |

Idle CPU over 5 min with 500 items: 0 ms of CPU time = 0% of the machine. Sockets: 0 TCP / 0 UDP.

### Search, 500 items
- filled 500 items in 17 ms
- search "": 200 rows, median 0.48 ms, p95 0.81 ms
- search "בית": 200 rows, median 1.44 ms, p95 2.00 ms
- search "clipboard": 200 rows, median 1.60 ms, p95 3.12 ms
- search "item-4242": 0 rows, median 0.03 ms, p95 0.11 ms
- search "ש": 200 rows, median 0.59 ms, p95 0.74 ms
- search "עולם hello": 200 rows, median 1.45 ms, p95 1.57 ms
- search "chrome": 167 rows, median 0.49 ms, p95 0.58 ms
- search "zzzz-not-found": 0 rows, median 0.02 ms, p95 0.04 ms
- data folder size: 0.5 MB

### Search, 10000 items
- filled 10000 items in 540 ms
- search "": 200 rows, median 0.37 ms, p95 1.18 ms
- search "בית": 200 rows, median 28.63 ms, p95 43.22 ms
- search "clipboard": 200 rows, median 33.40 ms, p95 34.47 ms
- search "item-4242": 1 rows, median 0.15 ms, p95 0.60 ms
- search "ש": 200 rows, median 0.57 ms, p95 0.91 ms
- search "עולם hello": 200 rows, median 31.02 ms, p95 42.51 ms
- search "chrome": 200 rows, median 12.52 ms, p95 14.12 ms
- search "zzzz-not-found": 0 rows, median 0.04 ms, p95 0.18 ms
- data folder size: 11 MB

Targets from the plan: idle ≤ 40 MB (hard max 60 MB, stretch < 15 MB), CPU < 0.2%, search p95 < 100 ms, popup open < 150 ms, zero network sockets.
