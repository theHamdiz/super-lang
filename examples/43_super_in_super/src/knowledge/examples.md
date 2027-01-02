<!--
id: hello-api
title: Hello API
path: examples/00_hello_api
kind: backend
summary: The smallest complete JSON API: routes, validation, and tests without a socket.
highlights: std.net.http; http.simulate; tests
file: 00_hello_api/src/main.sr
-->
<!--
id: space-shooter
title: 2D Arcade Space Shooter
path: examples/01_space_shooter
kind: game
summary: A game for the terminal: component loops, a collision grid, waves, a pilot for the demo; its `state` world survives hot reload.
highlights: component loops; state; std.game.ecs; std.tui
file: 01_space_shooter/src/main.sr
-->
<!--
id: task-api
title: Task and auth API
path: examples/02_task_api
kind: backend
summary: Four modules: users and tasks in SQLite, Argon2id password hashes, signed tokens, and integration tests of every route.
highlights: std.net.http; std.db.sqlite; std.sec.jwt; or err; private fields
file: 02_task_api/src/main.sr
-->
<!--
id: log-analyzer
title: Log analyzer
path: examples/03_log_analyzer
kind: data
summary: Counts a million log lines by level, service and error, with latency percentiles, on sixteen workers fed by a channel.
highlights: pipelines; sum types; chan; spawn and await; embed
file: 03_log_analyzer/src/main.sr
-->
<!--
id: law-verify
title: Laws and proofs
path: examples/04_law_verify
kind: verification
summary: A ledger whose rules are written as `#law` and proved by `super verify`.
highlights: #law; #proof; #requires; #ensures; super verify
file: 04_law_verify/src/main.sr
-->
<!--
id: roguelike
title: Roguelike dungeon
path: examples/04_roguelike_dungeon
kind: game
summary: A turn-based game: rooms from binary space partitioning, lines of sight, rats that hunt with A*, drawn in the terminal.
highlights: std.game.ai; A*; std.tui
file: 04_roguelike_dungeon/src/main.sr
-->
<!--
id: tower-defense
title: Tower defense
path: examples/05_tower_defense
kind: game
summary: 50,000 creeps in arrays of numbers; towers find targets through a spatial grid that is built every tick.
highlights: spatial grid; columns; std.math.noise
file: 05_tower_defense/src/main.sr
-->
<!--
id: physics-sandbox
title: Physics sandbox
path: examples/06_physics_sandbox
kind: game
summary: Discs in a box with bounce, friction and spin; a quadtree finds the contacts.
highlights: quadtree; spawn; std.math.rand
file: 06_physics_sandbox/src/main.sr
-->
<!--
id: chat-broker
title: Chat broker
path: examples/07_realtime_chat_broker
kind: backend
summary: A chat server: one task owns all rooms, clients connect over WebSocket, pings find dead connections.
highlights: std.net.ws; chan; select; takeover
file: 07_realtime_chat_broker/src/main.sr
-->
<!--
id: kv-cache
title: Key-value cache
path: examples/08_kv_cache_engine
kind: systems
summary: Shards owned by tasks, commands over channels, expiry, a size bound, and write-behind to Redis.
highlights: chan; after; std.db.redis
file: 08_kv_cache_engine/src/main.sr
-->
<!--
id: http-load-tester
title: HTTP load tester
path: examples/09_http_load_tester
kind: cli
summary: Worker tasks send requests to a real server and measure them; percentiles and a histogram.
highlights: std.net.http; spawn; std.cli.cmd
file: 09_http_load_tester/src/main.sr
-->
<!--
id: mapreduce-kv
title: Map-reduce word count
path: examples/10_mapreduce_kv
kind: data
summary: Counts words and word sequences of a text; the hash of a key chooses its reducer.
highlights: embed; spawn; std.sec.hash
file: 10_mapreduce_kv/src/main.sr
-->
<!--
id: voxel-raycast
title: Voxel raycaster
path: examples/11_voxel_raycast
kind: game
summary: Walks rays through a voxel grid in short steps, one scan line per step of a parallel loop.
highlights: par; std.math.core
file: 11_voxel_raycast/src/main.sr
-->
<!--
id: boids
title: Boids
path: examples/12_boids_flocking
kind: game
summary: Flocking with a fixed number of agents in flat arrays.
highlights: arrays of numbers; for parallel
file: 12_boids_flocking/src/main.sr
-->
<!--
id: multiplayer-tick
title: Multiplayer tick
path: examples/13_multiplayer_tick
kind: game
summary: An authoritative simulation with a fixed 60 Hz step.
highlights: fixed time step; state
file: 13_multiplayer_tick/src/main.sr
-->
<!--
id: tcp-broker
title: TCP message broker
path: examples/14_tcp_message_broker
kind: backend
summary: A broker over TCP: length-prefixed binary frames, topics, one queue per subscriber.
highlights: std.net.tcp; binary frames; chan
file: 14_tcp_message_broker/src/main.sr
-->
<!--
id: http-radix
title: HTTP radix router
path: examples/15_http_radix_framework
kind: backend
summary: An HTTP router on a radix tree, with parameters, wildcards, 404 and 405.
highlights: radix tree; std.net.http
file: 15_http_radix_framework/src/main.sr
-->
<!--
id: resp-lru
title: RESP LRU cache
path: examples/16_resp_lru_cache
kind: systems
summary: A server that speaks the Redis protocol in front of an LRU cache with constant-time eviction.
highlights: RESP; LRU; std.net.tcp
file: 16_resp_lru_cache/src/main.sr
-->
<!--
id: log-ingest
title: Log ingest pipeline
path: examples/17_log_ingest_pipeline
kind: data
summary: Parses log text in worker tasks and joins their summaries; memory stays bounded.
highlights: chan; spawn; sum types
file: 17_log_ingest_pipeline/src/main.sr
-->
<!--
id: rigidbody
title: Rigid body sandbox
path: examples/18_rigidbody_sandbox
kind: game
summary: Fixed-step integration and contacts over arrays per field.
highlights: std.game.physics2d; arrays per field
file: 18_rigidbody_sandbox/src/main.sr
-->
<!--
id: ws-multiroom
title: WebSocket rooms
path: examples/19_ws_multiroom_chat
kind: backend
summary: Many rooms over one WebSocket; numbered messages let a client catch up after a break.
highlights: std.net.ws; binary messages; rooms
file: 19_ws_multiroom_chat/src/main.sr
-->
<!--
id: game-server-ws
title: Game server over WebSocket
path: examples/20_game_server_ws_sync
kind: game
summary: A 60 Hz server that alone moves the players; clients predict and correct themselves.
highlights: std.net.ws; fixed time step; prediction
file: 20_game_server_ws_sync/src/main.sr
-->
<!--
id: cli-ledger
title: Ledger on the command line
path: examples/21_cli_ledger
kind: cli
summary: Accounts and a book, driven through commands.
highlights: std.cli.cmd; methods
file: 21_cli_ledger/src/main.sr
-->
<!--
id: cli-ship
title: Release helper
path: examples/22_cli_ship
kind: cli
summary: Plans a release and writes its files.
highlights: std.cli.cmd; std.sys.fs
file: 22_cli_ship/src/main.sr
-->
<!--
id: tui-ops
title: Operations board
path: examples/23_tui_ops
kind: tui
summary: A live board of services in the terminal.
highlights: std.tui
file: 23_tui_ops/src/main.sr
-->
<!--
id: tui-inbox
title: Inbox
path: examples/24_tui_inbox
kind: tui
summary: An inbox driven by the keyboard.
highlights: std.tui
file: 24_tui_inbox/src/main.sr
-->
<!--
id: gui-studio
title: GUI studio
path: examples/25_gui_studio
kind: gui
summary: A desk of widgets that the session owns and paints.
highlights: std.gui; std.gui.window
file: 25_gui_studio/src/main.sr
-->
<!--
id: gui-atlas
title: GUI atlas
path: examples/26_gui_atlas
kind: gui
summary: A map with pins that place their own captions.
highlights: std.gui; std.gui.window
file: 26_gui_atlas/src/main.sr
-->
<!--
id: gui-todo
title: Todo app
path: examples/27_gui_todo
kind: gui
summary: A desktop todo list that lives in a SQLite file.
highlights: std.gui; std.db.sqlite
file: 27_gui_todo/src/main.sr
-->
<!--
id: gui-breakout
title: Breakout
path: examples/28_gui_breakout
kind: gui
summary: Bricks, a paddle and a ball in a window.
highlights: std.gui.window; std.game.fx
file: 28_gui_breakout/src/main.sr
-->
<!--
id: gui-invaders
title: Invaders
path: examples/29_gui_invaders
kind: gui
summary: A stepping row of aliens and a shot, in a window.
highlights: std.gui.window; std.game.fx
file: 29_gui_invaders/src/main.sr
-->
<!--
id: gui-snake
title: Snake
path: examples/30_gui_snake
kind: gui
summary: The head moves with each tick, eating grows it.
highlights: std.gui.window; std.game.fx
file: 30_gui_snake/src/main.sr
-->
<!--
id: notes-api
title: Notes API
path: examples/32_notes_api
kind: backend
summary: A JSON API that keeps its notes in SQLite, or in PostgreSQL through DATABASE_URL.
highlights: std.db.sqlite; std.db.postgres; std.db.migrate
file: 32_notes_api/src/main.sr
-->
<!--
id: super-in-super
title: Super in Super
path: examples/43_super_in_super
kind: language
summary: A compiler for Super that compiles itself: lexer, parser, type checker, macros, C emitter, C runtime.
highlights: recursive sum types; std.sys.proc; embed
file: 43_super_in_super/src/parser.sr
-->
<!--
id: bare-metal
title: Bare metal
path: examples/44_bare_metal
kind: systems
summary: A program without an operating system finds the devices of its machine by their registers.
highlights: std.sys.mem; #cfg; --target riscv64gc-unknown-none-elf
file: 44_bare_metal/src/main.sr
-->
<!--
id: coding-agent
title: Coding agent
path: examples/agent
kind: ai
summary: An agent loop with MCP tools and a token budget, against a stand-in for the model.
highlights: std.ai.mcp_client; std.ai.tokenizer
file: agent/src/main.sr
-->
<!--
id: dispatch
title: Dispatch on pairs
path: examples/algorithms
kind: language
summary: Picks a function by the types of two arguments: tuple `when`, `#symmetric`, matrices.
highlights: when (a, b); #symmetric; std.math.linalg
file: algorithms/src/main.sr
-->
<!--
id: interop-c
title: Super inside C
path: examples/interop_c
kind: interop
summary: A C program that runs Super and offers it functions of its own.
highlights: super.h; host.mathlib_lerp
file: interop_c/src/physics.sr
-->
<!--
id: interop-cpp
title: Super inside C++
path: examples/interop_cpp
kind: interop
summary: The same with the C++ `super::Engine` and lambdas.
highlights: super.hpp; host.damage_apply_hit
file: interop_cpp/src/combat.sr
-->
<!--
id: interop-rust
title: Super inside Rust
path: examples/interop_rust
kind: interop
summary: The same with `super_ffi::{Engine, Value}`.
highlights: super_ffi; host.rarity_score
file: interop_rust/src/ai.sr
-->
<!--
id: generics
title: Generic types and functions
path: examples/doc_generics
kind: language
summary: A stack, a pair and a tree for any type, functions with bounds, traits that bring methods along and ask for types and constants, a trait for a type that exists already, and laws about them.
highlights: Stack[T]; T: Ord; trait methods with a body; Item: type; extend; Dict[K, V]; #law
file: doc_generics/main.sr
-->
