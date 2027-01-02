# Part V — Ten Flagship Projects

Parts I and II taught the language, Part III the standard library, and Part IV showed what the C compiler gets to see. This part uses all of it. Each of the next ten chapters takes one program from the `examples/` directory, prints its complete source, explains the decisions in it, shows the output of `super test`, and ends with a few ideas for changes of your own.

Every listing is the file from the repository, and every project passes `super test` with Super 0.1.0.

| Chapter | Project | Directory | What it teaches |
|---|---|---|---|
| 33 | Arcade space shooter | `examples/01_space_shooter` | ECS, `state` and hot reload, a collision grid, a pilot for the demo |
| 34 | Task and auth REST API | `examples/02_task_api` | Modules with private fields, SQLite, password hashes, JWT, tests without a socket |
| 35 | Log analyzer | `examples/03_log_analyzer` | Pipelines, sum types, channels and workers, percentiles, `embed` |
| 36 | Roguelike dungeon | `examples/04_roguelike_dungeon` | A dungeon generator, lines of sight, A*, a turn-based game in the terminal |
| 37 | Tower defense | `examples/05_tower_defense` | 50 000 creeps in columns, a grid built every tick, VM against native code |
| 38 | Physics sandbox | `examples/06_physics_sandbox` | Impulses with friction, a quadtree, tasks that return values |
| 39 | Realtime chat broker | `examples/07_realtime_chat_broker` | One task that owns the state, WebSocket, `select` with `after` |
| 40 | Sharded KV cache engine | `examples/08_kv_cache_engine` | One task per shard, expiry, eviction, batches for Redis |
| 41 | HTTP load tester | `examples/09_http_load_tester` | Workers and a channel of tickets, percentiles, options |
| 42 | Map-reduce engine | `examples/10_mapreduce_kv` | Tasks that return maps, hashing keys to reducers, `embed` |

All ten are built the same way. The rules of the program are in small functions that take values and return values. Clocks, sockets and random numbers are at the edge. Most tests pass in the time or a random generator with a fixed seed, and so can compare exact values. The tests of the servers in chapters 39 and 41 connect to a real server on a free local port.

To run any project from the repository root:

```bash
super test examples/01_space_shooter/
```

You can also `cd` into the directory and run `super test .`, which is what the output blocks below show.

---

## 33. Project 1 — The Arcade Space Shooter

Rows of enemies march across the terminal and come one row closer at every turn; you steer a ship under them and shoot. Everything on the field, the ship, the enemies and the shots, is an *entity* of one ECS world (chapter 20), and the game is a few loops over those that have the right components.

### 33.1 Architecture

- **Components** are small structs: `Pos`, `Vel`, `Collider`, `Enemy` and `Sprite`. An enemy has all five. The ship and the shots have no `Enemy`, and that is how the loops tell friend from foe.
- **`state world`** and **`state game`** are the whole game. Because they are `state`, they keep their values when you edit the source under `super run --watch`.
- **`step(key)`** is one frame: a new wave if none is left, the key, movement, borders, collisions. It knows neither a terminal nor a clock, so the tests and the demo call it as the player does.
- **`play`** and **`demo`** are the two ways to call it: one with keys from the terminal, 20 times a second, and one with a pilot that presses the keys, as fast as it goes.

### 33.2 The complete source

<!-- source: examples/01_space_shooter/src/main.sr -->

### 33.3 Walkthrough

**Loops over components.** `for (pos: Pos), (ball: Collider), @(enemy: Enemy) in world` visits every entity that has all three, with `it` as its id. `@` marks what the loop may change. `update` says `par` instead of `for`: every entity only changes itself, so the order does not matter, and native code may move several at once.

**Despawning while a loop runs.** `collide` and `hold_borders` remove entities from the world that they loop over. That is allowed; `world.is_alive(other)` then keeps a shot that has already hit one enemy from hitting a second.

**Finding what touches.** Comparing every enemy with every shot would do for this field, but the grid is the pattern to know. `SpatialGrid` sorts bodies into cells of 4 by 4. No radius is above 2, so what touches a body lies in its cell or in one of the eight around it, and `touching` looks at nothing else. Two circles touch when the squared distance is at most the squared sum of their radii; that needs no square root.

**A pilot instead of a recording.** `pilot` answers a `Key`, like the keyboard. It works out where the lowest enemy will be when a shot gets there, and steers under that place. With it, `--demo 600` plays a game that is the same every time and needs no terminal.

**Layout contracts.** `#assert_size(Pos, 16)` stops the build when somebody adds a field to `Pos`. The movement loop reads these structs in bulk, so their size is worth a line.

**What the tests compare with.** The grid test strews 200 bodies and demands exactly what comparing with *all* bodies finds. The other tests place things by hand and state the outcome: two shots at an enemy with one hit point left, and one of them flies on.

### 33.4 Running it

```bash
super run examples/01_space_shooter/                  # play
super run --watch examples/01_space_shooter/          # play, and edit the source meanwhile
super run examples/01_space_shooter/ -- --demo 200    # let the pilot play
super test examples/01_space_shooter/
```

The demo prints the field with only the ship on it, and then the field after 200 frames:

```text
 SCORE=2000 HP=3 WAVE=2
┌────────────────────────────────────────┐
│      w   w   w   w   w   w   w   w     │
│  M   M   M   M   M   M   M   M         │
│                                        │
│                             |          │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                                        │
│                         A              │
└────────────────────────────────────────┘
```

The tests report (paths shortened):

```text
Finished  main.sr: 274 assertion(s) passed
Finished  super test: 274 passed, 0 file(s) failed
```

There are 8 test blocks. Most of the assertions come from the grid test, one for each of its 200 bodies.

### 33.5 Make it yours

1. **Let them shoot back.** Give a shot of an enemy a positive `vy` and a component `Bomb`, and let the ship lose a life in `collide`.
2. **A shield.** Add a component `Shield{left: i64}` to the ship and spend it before `health`.
3. **Edit while playing.** Start with `--watch`, change `SHOT_SPEED` or the glyph in `launch`, and save. The wave goes on where it was.

### 33.6 Pitfalls

- A changed `launch` only shows after `r`: the running game keeps the ship it has.
- `world.get(id, "Pos")` answers a copy. To change a component, use `@world.add(id, …)` or a loop with `@`.
- With a larger radius than half a cell, the grid would miss things. Change `CELL` with it; `COLS` and `ROWS` follow.

---

## 34. Project 2 — The Task and Auth REST API

A backend that you could run: users register and log in, and each keeps a list of tasks that nobody else sees. Users and tasks live in SQLite, passwords are stored as Argon2id hashes, and a login answers a signed token that every task route wants to see.

### 34.1 Architecture

| File | Responsibility |
|---|---|
| `models.sr` | The tables, the shapes of requests, and all SQL: `Users`, `TaskList` |
| `auth.sr` | Tokens: who is asking? |
| `routes.sr` | `Api`: requests into calls of the models, results into answers |
| `main.sr` | The app with its middleware, the command line, and the integration tests |

| Route | Body | Answers |
|---|---|---|
| `POST /api/register` | `name`, `password` | 201, or 409 when the name is taken |
| `POST /api/login` | `name`, `password` | 200 with a `token`, or 401 |
| `GET /api/tasks` | | 200 with all tasks of the user |
| `POST /api/tasks` | `title` | 201 with the task |
| `GET /api/tasks/:id` | | 200 with the task |
| `PUT /api/tasks/:id` | `title`, `done` | 200 with the changed task |
| `DELETE /api/tasks/:id` | | 200 with the task that was |

A body that is not the JSON it should be gives 400, one with an impossible value 422, another content type 415, a task route without a good token 401, and a task that is not there, or not yours, 404.

### 34.2 `models.sr`

<!-- source: examples/02_task_api/src/models.sr -->

**The fields that matter are private.** `TaskList` has `-db` and `-owner`. Another file cannot build one with a wrong owner by accident, nor run its own SQL; it calls `TaskList.of(db, owner)`, and from there on every statement carries `owner_id = …`. So "is this task mine?" is not a check that a route could forget.

**The hash never leaves.** `Users.login` reads the hash, compares, and answers an id. No struct has a field for it, so no route can send it out.

**Numbered parameters.** `$1` is the first value of the array, wherever it stands in the statement. Values are bound, never pasted into the text, so a title such as `'); DROP TABLE tasks; --` is only a title.

### 34.3 `auth.sr`

<!-- source: examples/02_task_api/src/auth.sr -->

`Auth.new` refuses a short secret, because with a guessed one anybody signs tokens. `user_of` answers `none` for every kind of bad token; the client learns only that it has to log in.

### 34.4 `routes.sr`

<!-- source: examples/02_task_api/src/routes.sr -->

Every handler reads from top to bottom, and leaves at the first thing that is wrong: `req.json(CreateTask) or err { return bad_request(…) }`. The type says what the body must look like, so a missing or mistyped field is an error with a text, not a `none` that shows up later. `self.tasks(req) or return login_first()` is the whole access control: without a user there is no `TaskList`, and without a `TaskList` no way to a task.

### 34.5 `main.sr`

<!-- source: examples/02_task_api/src/main.sr -->

**The secret comes from the environment.** There is no default: without `TASK_API_SECRET` the program says what to do and exits with status 1. A default in the source would work in production too, and everybody could read it.

**Tests without a socket.** `TestClient` hands a request to the app, through all its middleware, and gives back the answer. Each test has a database of its own in memory. They compare the exact JSON, and they make bad tokens themselves: one signed with another secret, and one that has expired.

### 34.6 Running it

```bash
export TASK_API_SECRET=$(openssl rand -hex 32)
super run examples/02_task_api/                       # listens on 127.0.0.1:8787, keeps tasks.db
super run examples/02_task_api/ -- --port 9000 --db /tmp/other.db
super run examples/02_task_api/ -- --self-test        # one user's way through the API, no port
super test examples/02_task_api/
```

A conversation with it:

```text
$ curl -H 'Content-Type: application/json' -d '{"name":"amina","password":"correct horse"}' localhost:8787/api/register
{"name":"amina"}
$ curl -H 'Content-Type: application/json' -H "Authorization: Bearer $TOKEN" -d '{"title":"Ship"}' localhost:8787/api/tasks
{"done":false,"id":1,"title":"Ship"}
$ curl localhost:8787/api/tasks
{"error":"log in first"}
```

The tests report (paths shortened):

```text
Finished  auth.sr: 6 assertion(s) passed
Finished  main.sr: 52 assertion(s) passed
Finished  models.sr: 9 assertion(s) passed
Finished  routes.sr: 0 assertion(s) passed
Finished  super test: 67 passed, 0 file(s) failed
```

There are 12 test blocks. `routes.sr` has none of its own: the tests in `main.sr` call every route.

### 34.7 Make it yours

1. **Pages.** Let `GET /api/tasks` take `?after=ID` and add `AND id > $2 … LIMIT 50` to the query.
2. **Slow down guessing.** Count failed logins of a name in a table, and answer 429 for a while after the fifth.
3. **Change the schema.** `CREATE TABLE IF NOT EXISTS` does not change a table that is there. `examples/32_notes_api` shows migrations, and the same program on PostgreSQL.

### 34.8 Pitfalls

- A token stays good until it expires, whatever happens to the user meanwhile. That is the price of not asking the database; keep `TOKEN_SECONDS` short.
- With a new secret, all tokens given out before are void and everybody has to log in again.
- The server speaks plain HTTP on the loopback address. Put a proxy with TLS in front of it before a password travels over a network.

---

## 35. Project 3 — The Log Analyzer

A million log lines: how many failed, why, and how slow was the rest? The program makes its own log, always the same one, or reads yours, and spreads the work over sixteen workers.

### 35.1 Architecture

- **`parse`** turns a line into a `Record`, or fails with a reason. What became of the request is a `Status`: `Fine`, `Slow(ms)` or `Failed(code, reason)`.
- **`Tally`** is everything the program counts. `Tally.of(text)` counts some lines, and `join` adds two tallies. Because the order of adding does not matter, neither does which worker counted what.
- **`Chunk`** is work for one worker: lines to make and count (`Made`), or lines from a file (`Read`).
- **`analyze(feed)`** starts the workers, lets `feed` send the chunks, and adds up what the workers answer.

### 35.2 The complete source

<!-- source: examples/03_log_analyzer/src/main.sr -->

### 35.3 Walkthrough

**A pipeline that drops what is broken.** `rows.map(parse(it) or none).keep(it != none)` parses every line and keeps the good ones. The number of broken ones is the difference of two lengths. `group_by(it.level)` then answers a map from each level to its records.

**The sum type at work.** `when it.status` has one arm for each case, and `Status.Failed { reason }` takes the reason out of the case that has one. A `when` that leaves out a case is a compile error (E0202), so a new kind of status cannot be forgotten here.

**Percentiles without sorting.** `latency[ms]` counts the answers that took that long. The 95th percentile is where the running sum passes 95 % of all. Such a histogram has a fixed size, and two of them add up; two sorted lists do not. The last place collects everything from `LONGEST` on, so a percentile up there reads as 5000 ms.

**Workers and a channel.** `spawn count_chunks(chunks)` starts a task that takes chunks until the channel is closed, and `await` gets its tally. The channel holds sixteen chunks at most: `feed` waits when the workers are behind, so of a log that the program makes, only a few chunks are in memory at a time. `scope` makes sure that no worker outlives the function.

**The same log every time.** `make_lines(start, count)` seeds its random numbers with the number of its first line. So a chunk has the same lines whichever worker makes it, and whenever.

**What the tests compare with.** The numbers for `assets/sample.log` were counted by hand; it is embedded into the program, so the test needs no file. For a made log, the tests search its text for ` api 503 ` and the like, and sort all latencies to check the percentiles.

### 35.4 Running it

```bash
super run examples/03_log_analyzer/                       # a million lines of its own
super run examples/03_log_analyzer/ -- --file server.log
super test examples/03_log_analyzer/
```

```text
1000000 lines, 1058 malformed
by level
  ERROR                   19973
  INFO                   953317
  WARN                    25652
by service
  api                    249769
  auth                   249215
  billing                250044
  search                 249914
why requests failed
  connection reset         6700
  out of memory            6686
  upstream timeout         6587
25652 answers took longer than 500 ms
latency: p50 29 ms, p95 278 ms, p99 1081 ms
```

Built with `super build --release`, that took between 4 and 7 seconds and 69 MiB of memory at its peak, on a desktop processor with 32 hardware threads that had other work too. All cores together spent 62 to 70 seconds. A tenth of the lines needed 67 MiB: the memory does not grow with the log. A program that uses channels is built with the VM inside, so the built program is no faster than `super run`, which took 3.5 and 4.6 seconds in the same minute in which the built one took 4.0 and 4.4.

With `--file` the whole file is read into memory first.

```text
Finished  main.sr: 40 assertion(s) passed
Finished  super test: 40 passed, 0 file(s) failed
```

There are 4 test blocks.

### 35.5 Make it yours

1. **Errors per minute.** Group by `parts[0][0..16]` as well, and print the worst minute.
2. **Your own format.** Only `parse` knows what a line looks like. Change it, and `assets/sample.log` with it.
3. **Percentiles per service.** Give `Tally` a histogram for each service, and add them up in `join`.

### 35.6 Pitfalls

- A worker that loops over a channel ends when the channel is closed. Without `chunks.close()`, `await` would wait forever.
- The VM copies a text that it hands to a function. That is why `pieces` halves a file again and again instead of cutting one piece after another from its front.

---

## 36. Project 4 — The Roguelike Dungeon

You wake up in a dark dungeon. There is gold in the rooms, there are potions, and there are rats, which sleep until they see you. Three levels down is the way out. The dungeons are dug from a seed, so number 7 is the same dungeon for everybody.

### 36.1 Architecture

- **`Dungeon.dig`** makes the map: solid rock is cut into parts, each part gets a room, and corridors join them.
- **`sees`** decides whether there is a free line between two cells.
- **`Game`** has the map, the rats, the items and you. `turn(dx, dy)` is one turn: you go or hit, then every rat that is awake takes a step.
- **`Grid`** of `std.game.ai` finds the shortest way for the rats (`astar`) and all distances at once for the pilot (`flood`).
- **`draw`** paints into a `Screen` of `std.tui`; `play` shows it in the terminal, `demo` prints it.

### 36.2 The complete source

<!-- source: examples/04_roguelike_dungeon/src/main.sr -->

### 36.3 Walkthrough

**Cutting the rock (BSP).** `split` cuts an area in two, calls itself for both halves, and stops when a part is too small to cut. Then it digs a room somewhere inside. On the way back it joins the two halves with a corridor from a room of one to a room of the other. So after every cut the two sides are joined, and in the end every room is reachable. A room leaves at least one cell of rock at the edge of its part, so two rooms never touch.

**Lines of sight.** `sees` walks along the straight line between two cells and asks whether each cell on it is free. Sometimes the line runs exactly between two cells; then it may keep to one side, but not change it. The point of this rule is that it is the same from both ends: a rat sees you exactly when you see it. `hunt` relies on that, and looks up `self.seen` instead of drawing the line again from every rat.

**What you know and what you see.** `known` are the cells that you have ever seen; they stay on the map in gray. `seen` are those in sight now, and only there do you see rats.

**Rats.** `astar(…)[1]` is the next cell on the shortest way. If you stand there, the rat snaps at you, and half the time it bites; if another rat does, it waits.

**The pilot.** `flood` counts the steps from you to every cell, so the nearest item is one comparison each. The pilot knows the whole map, which you do not. It takes everything, hits what is next to it, and leaves the stairs for last.

**What the tests compare with.** Sixty dungeons are flooded by a search written in the test itself, and it has to reach every floor cell. The shadow of a pillar and the view through a door are drawn by hand. A rat that hunts must come exactly one step closer each turn, as `flood` counts them.

### 36.4 Running it

```bash
super run examples/04_roguelike_dungeon/                         # arrows or wasd, r restarts, q quits
super run examples/04_roguelike_dungeon/ -- --seed 7             # another dungeon
super run examples/04_roguelike_dungeon/ -- --demo 200           # 200 turns of the pilot
super test examples/04_roguelike_dungeon/
```

After 200 turns in dungeon 1:

```text
HP=11 GOLD=43 LEVEL=1
           ######                     ##########
           #....#                     #........#
           #....# ##################  #........#
           #....###........##......#  #........#  ######
           #...............##......#  #........####........#
           #....###........##......#  #....................#
           #....# #................#  #....................#
           #....# #........#######.#  #........####........#
           ###### #........#     #.#  #........#   ####.####
                  #........#     #.#  ######.###        #
                  ##########     #.#       #.#
                               ###.##  #####.####
         ################      #....#  #........#
         #.......##.....#      #....#  #........#
         #.......##.....########....####........#
         #...................................@........>
         #.......##.....########....####........###
         ##########.....#      #....#  #........#
                  #######      #....#  ##########
                               ######
```

```text
Finished  main.sr: 8497 assertion(s) passed
Finished  super test: 8497 passed, 0 file(s) failed
```

There are 10 test blocks. Most of the assertions ask about the rock around the map and about pairs of rooms.

### 36.5 Make it yours

1. **Another monster.** Give `Rat` a `kind` that is a sum type: a bat that moves at random, a snake that never leaves its room.
2. **Doors.** Put one where a corridor enters a room. A closed door blocks the sight but not the way.
3. **A torch that burns down.** Make `SIGHT` a field of `Game` that shrinks, and let an item fill it up.

### 36.6 Pitfalls

- `grid.set(x, y, false)` *frees* a cell: the flag says "blocked". A new dungeon starts with all cells at 1.
- `astar` answers an empty list when there is no way. Here every cell is reachable, and the tests say so; in another map, ask before you take `[1]`.
- A `for` inside a `for` hides the outer `it`. Name the variable, as in `for y in …`, when you need both.

---

## 37. Project 5 — Tower Defense at 50 000 Creeps

Fifty thousand creeps walk a winding road in five waves. Towers beside it shoot shells at whoever has come farthest, a kill earns gold, and gold buys the next tower. The question is how a tower finds its target without looking at fifty thousand creeps.

### 37.1 Architecture

- **`Road`** is a list of points, a tenth of a unit apart. A creep has only come some way along it; where that is, is a lookup.
- **`Game`** holds the creeps as *columns*: one array of ways, one of speeds, one of hit points. A tick runs through plain numbers, and creep 17 is index 17 in each.
- **`CreepGrid`** sorts the creeps into square cells, anew in every tick.
- **`Tower`** and **`Shell`** are few, so they are ordinary structs in lists.
- **`step`** is one tick: creeps march, shells fly, towers fire, gold is spent.

### 37.2 The complete source

<!-- source: examples/05_tower_defense/src/main.sr -->

### 37.3 Walkthrough

**Two passes build the grid.** `CreepGrid.build` first counts how many creeps each cell gets. Running sums turn the counts into the place where each cell starts, and the second pass puts every creep there. The result is two flat arrays, `first` and `members`, instead of a thousand small lists, and it costs two short loops over the creeps.

**Asking the grid.** `near(x, y, reach)` looks only into the cells that the circle can touch, and then measures the real distance. The cells of one row lie side by side in `members`, so each row is one loop. Towers ask with their range and shells with the radius of their blast.

**Whom to shoot.** `target` takes the creep in range that has come the farthest, as it is the first to get through. The shell remembers its index and follows it. If the creep dies on the way, its last place is still in `x` and `y`, and the shell bursts there.

**No chance at all.** The speeds come from `value1` and the places across the road from `nz_unit2`: noise functions that answer the same number for the same input. So a game is a function of the number of creeps.

**What the tests compare with.** The grid has to find exactly what measuring the distance to every one of 3000 creeps finds, for 200 random circles, some of them beyond the edge of the map. The target of a tower is checked the same way. And in every tick of a whole game, the living, the killed and those who got through add up to all.

### 37.4 Running it

```bash
super run examples/05_tower_defense/ -- --creeps 5000
super build --release examples/05_tower_defense/
examples/05_tower_defense/target/release/05_tower_defense
super test examples/05_tower_defense/
```

All 50 000:

```text
tick 0: 0 on the road, 0 killed, 0 through, 0 towers
tick 100: 9225 on the road, 9160 killed, 0 through, 45 towers
tick 200: 9588 on the road, 21087 killed, 0 through, 75 towers
tick 300: 18769 on the road, 29303 killed, 0 through, 91 towers
tick 400: 14127 on the road, 35950 killed, 0 through, 102 towers
tick 500: 8125 on the road, 41963 killed, 0 through, 112 towers
tick 600: 2587 on the road, 47254 killed, 216 through, 120 towers
tick 691: 0 on the road, 48290 killed, 1710 through, 121 towers
```

As a release build this took 0.09 seconds in a quiet moment of the same computer and 0.23 in a busy one; the VM needed about 50 seconds for the same output. Loops over numbers are what native code is for.

```text
Finished  main.sr: 6715 assertion(s) passed
Finished  super test: 6715 passed, 0 file(s) failed
```

There are 8 test blocks.

### 37.5 Make it yours

1. **Another kind of tower.** One that hits everything near it at once, with `near` and no shell; one that slows creeps down for a while.
2. **Better places.** The towers go wherever the formula in `build` puts them. Let them go where the most creeps got through.
3. **Watch it.** Draw the road, the creeps per cell and the towers into a `Screen` of `std.tui`, as in chapter 36.

### 37.6 Pitfalls

- The grid is a picture of one moment. `march` moves the creeps and builds it again, and everything after that in the tick may use it.
- `near` must skip the dead: they stay in the grid until the next tick. Without `hp > 0`, one kill would pay twice.
- Columns are more to write than a list of structs, and they pay off only when there are many. The towers and shells of this game are structs for that reason.

---

## 38. Project 6 — The Physics Sandbox

Discs fall into a box, bounce off its walls and off each other, start to spin where they rub, and come to rest in a pile. A program like this has four parts: move the discs, find the pairs that could touch, resolve the contacts, and draw a picture. Each part here is the real method in its shortest form.

### 38.1 Architecture

- **`Disc`** has a place, a speed, a spin, a radius and a mass. Its methods move it, bounce it off the walls and compute its energy.
- **`collide`** resolves the contact of two discs with one impulse: a push along the line between the centres, and friction along the rim.
- **`Quadtree`** holds each disc in the smallest square that is as wide as the disc, and finds the discs near another one.
- **`integrate`** splits the discs among tasks and joins the shares in order.
- **`World.step`** puts these together, and `World.draw` turns the discs into text.

### 38.2 The complete source

<!-- source: examples/06_physics_sandbox/src/main.sr -->

### 38.3 Walkthrough

**Speed first, then place.** `move` changes the speed and then uses the new speed to change the place. The other order looks the same on paper and adds a little energy at every step, until a pile of discs begins to jump. The test `a fall follows the closed form of the integrator` compares 100 steps with a formula.

**One impulse, two directions.** `collide` takes both discs with `@`, because it changes both. It first pushes them apart, the lighter one further. Then it works out one impulse and gives it to `b`, and the opposite to `a`. So the sum of all momenta stays what it was, whatever the numbers are. The test with 200 random hits checks this for the momentum, for the angular momentum and for the centre of mass, and it checks that no hit adds energy.

**Friction has a limit.** `stop` is the impulse that would end the sliding at once. `clamp` cuts it to `friction` times the hit: a hard hit can turn a disc a lot, a light touch only a little.

**A tree in an array.** The nodes of the quadtree are elements of one array, and a node names its first child by position. There are no pointers to manage, and a copy of the tree is a copy of a value. A disc may stick out of its square, which is why `near` looks further than the square itself. The test compares the pairs with a double loop over all discs, and also wants fewer than a fifth of all pairs, because a tree that returns everything would find every contact too.

**Tasks that cannot disturb each other.** `integrate` gives each task a part of the array. A part is a value, so a task changes its own discs and returns them. The shares are joined in order, and the result is the same for 1 task and for 64. The test compares it with a plain loop.

**Copies in `step`.** `a, b = self.discs[pair[0]], self.discs[pair[1]]` takes two copies, `collide` changes them, and the next line stores them again. Discs that do not touch are not written back.

### 38.4 Running it

```text
$ super run examples/06_physics_sandbox/src/main.sr
t = 0 s, energy 1451, 0 contacts so far
................................................................
...............................oo...............................
..............................oooo.............oooo.............
.......oooo...................................ooooo.............
................................................................
................................................................
.........................oooo...................................
................ooooo....oooo...................................
....o...........ooooo.........o............oo...........oooo....
...ooo......................ooooo........oooooo........ooooo....
.........o...................ooo.........ooooo.....ooo..........
........ooo......................ooooo.............oo...........
.......o.........................ooooo..........................
.....oooo.......................................................
.......o........................................................
................................................................
```

The program goes on with the pictures after one and two seconds. The last line says `t = 2 s, energy 540, 40 contacts so far`, above a picture in which all discs are in the lowest six rows.

```text
$ super test examples/06_physics_sandbox
Finished  examples/06_physics_sandbox/src/main.sr: 1262 assertion(s) passed
Finished  super test: 1262 passed, 0 file(s) failed
```

There are eight tests. Most of the assertions are in the one with the random hits. Each test compares with something that does not use the code under test: a formula, a double loop, or a law of physics.

### 38.5 Make it yours

1. **Other shapes.** Make the body a sum type of discs and boxes, and choose the contact test with `when`.
2. **Quieter piles.** Resolve the contacts of a step several times instead of once, and compare how deep the discs sink into each other.
3. **A window.** Give the discs to a drawing as chapter 43 does, instead of drawing with characters.
4. **More at once.** Let the search for pairs run in tasks too. The tree does not change while it is searched if you first insert all discs.

### 38.6 Pitfalls

- Keep `dt` a parameter with a fixed value. With the time since the last picture as `dt`, the result depends on how busy the machine is, and no test can say what it must be.
- Compare floats from a simulation with `m_close` or a bound. `assert_eq` accepts a difference of 0.000000001, which a sum of many steps can exceed.

---

## 39. Project 7 — The Realtime Chat Broker

This is a chat server that programs can connect to: rooms over WebSocket, a list of who is there over plain HTTP, and pings that find dead connections. All of it stands on one idea. Only one task ever touches the rooms, and everybody else sends it messages.

### 39.1 Architecture

- **The hub** is a task that owns a map from room to members. It receives events from a channel: somebody joins, says something, leaves, or asks who is there.
- **Each connection** has two tasks. The reader turns what arrives into events. The writer sends what the hub has put into the member's queue.
- **Heartbeats**: the writer sends a ping at fixed times, and the reader gives up when nothing has come back for three of them.
- **Backpressure**: at most `Backlog` messages wait for one member. Whoever is further behind leaves the room.
- **The app** has two routes: `/rooms/:room` lists the members, and `/rooms/:room/chat` becomes a WebSocket.

### 39.2 The complete source

<!-- source: examples/07_realtime_chat_broker/src/main.sr -->

### 39.3 Walkthrough

**An owner instead of a lock.** `hub` is a loop over a channel with a `when` for the kind of event. The rooms are a local variable of that function. Two people who join at the same moment do so one after the other, because the channel has an order. That same order is why everyone in a room reads the messages in the same sequence, which the first test checks with 40 messages from two senders.

**Answers.** An event that needs an answer brings a channel for it: `Event.Join(who, answer)`. The connection sends the event and waits on `answer.recv()`.

**Two tasks for one connection.** `chat` reads and `deliver` writes, both on the same `WsConn`. `deliver` waits for two things at once: the next message in the queue, or the time of the next ping. `after due - monotonic_ms()` takes a number of milliseconds that is computed anew in each round, so a busy room cannot push the ping further and further away.

**How a connection ends.** The reader stops when the client leaves, when the connection breaks, or when `recv` has waited for three heartbeats. It sends `Event.Part`, the hub closes the member's queue, the closed queue ends the writer, and `await writer` returns. Nobody has to stop a task from outside.

**A slow client.** Before the hub queues a message, it looks at how many wait there already. It never waits for a member, because then one stuck telephone would stop every room. A test fills a queue that nobody reads and looks at who is left in the room. Such a client still says goodbye later, when somebody else may already use the name. So `Event.Part` compares the queues: two channels are equal only when they are the same channel.

**Taking over a connection.** `takeover(|conn| { … })` tells the web server that the handler wants the connection for itself. The server goes on with other requests while `chat` runs.

### 39.4 Running it

Without arguments, the program starts a server on a free local port, lets two clients talk, and prints what each of them reads:

```text
$ super run examples/07_realtime_chat_broker/src/main.sr
amina: join amina
amina: join omar
amina: chat amina welcome, omar
omar:  join omar
omar:  chat amina welcome, omar
amina: part omar
```

With `-- --serve 127.0.0.1:8080` it stays, and any WebSocket client can connect to `ws://127.0.0.1:8080/rooms/lobby/chat?user=amina`.

```text
$ super test examples/07_realtime_chat_broker
Finished  examples/07_realtime_chat_broker/src/main.sr: 22 assertion(s) passed
Finished  super test: 22 passed, 0 file(s) failed
```

Four of the six tests start the server and connect to it. Each waits until it has read that one client joined before the next one joins, because a finished handshake does not mean that the hub has heard of the client yet. The test of the heartbeat has a client that never reads and so never answers a ping, and waits until the others see it leave.

### 39.5 Make it yours

1. **History.** Let the hub remember the last messages of a room and send them to whoever joins. Example 19 does this, with numbered messages.
2. **Private messages.** Add an event with the name of the receiver, and decide what the sender hears when nobody has that name.
3. **Who are you?** Take the user from a signed token, as chapter 34 does, instead of from the address.
4. **Several rooms on one connection.** Example 19 shows a message format for it.

### 39.6 Pitfalls

- A message of a chat is not a request. If the handler of `/chat` did its work without `takeover`, it would hold up every other request.
- Do not send on a channel from its only reader. The hub never sends events to itself; if the channel were full, it would wait for itself.
- A test that waits for a server needs a limit. `join` sets a timeout of five seconds on the client, so a message that never comes is a failed test and not a test that hangs.

---

## 40. Project 8 — The Sharded KV Cache Engine

A cache keeps values in memory, forgets them when their time is over, and never grows beyond a bound. When many tasks use it, the usual answer is a lock. This one divides the keys among a few tasks instead. Each of them owns its part, and nobody else can reach it.

### 40.1 Architecture

- **`Shard`** is the cache itself, without tasks and without a clock: entries in an array, a map from key to position, and a rule for what to throw out.
- **`serve_shard`** is the task that owns one shard. It takes `Command` values from its inbox.
- **`Store`** is the handle that callers use. It picks the inbox by the hash of the key.
- **`write_behind`** collects changes and hands them on in batches, for example to a Redis server.

### 40.2 The complete source

<!-- source: examples/08_kv_cache_engine/src/main.sr -->

### 40.3 Walkthrough

**Time is an argument.** Every method of `Shard` gets `now`. The tests pass whatever time they like, so they check expiry to the millisecond without waiting. Only `serve_shard` reads a clock.

**Three ways to expire.** An entry whose time is over is dropped when somebody asks for its key. When room is needed, it may go whether or not it was read. And `count` sweeps the whole shard before it answers, so it never counts the dead.

**The hand of the clock.** A full shard has to choose a victim. To find the least recently used entry exactly, each read would have to move an entry in a list. `victim` does almost as well with one flag per entry: `get` sets it, and a hand that goes around the array clears it. The first entry that was not read since the last visit has to go. Example 16 does it the exact way, so you can compare the two.

**Deleting without moving everything.** `drop` puts the last entry into the free place and corrects its position in the map. The order of the entries changes, and nothing depends on it.

**The same key, the same task.** `inbox` takes the hash of the key modulo the number of shards. Two commands for one key therefore always wait in the same inbox and are carried out in the order in which they came. This is what the lock would have been for.

**Commands with answers.** `Get`, `Expire`, `Delete` and `Count` carry a channel for the answer; `Set` does not, so the caller of `set` goes on at once, unless 256 commands wait in that inbox already. `count` sends one command to each shard and adds up as many answers.

**Batches.** `write_behind` waits for the first change as long as it takes, and then takes more as long as each comes within 2 milliseconds, up to 100 in all. When a lot is going on, one round trip carries many changes. The function that writes a batch is a parameter, so one test can collect the batches in a channel and compare every change with the list it expects.

### 40.4 Running it

```text
$ super run examples/08_kv_cache_engine/src/main.sr
stored 200, user:3:7 is name 157
session: token, 30 ms later: gone
deleted: true, again: false
after 5000 more: 400, the bound is 400
```

```text
$ super test examples/08_kv_cache_engine
skipped (set SUPER_TEST_REDIS_URL): write-behind
Finished  examples/08_kv_cache_engine/src/main.sr: 3296 assertion(s) passed
Finished  super test: 3296 passed, 0 file(s) failed
```

The first of the seven tests runs 3000 random commands and compares each answer with a list of everything that was ever written, in which the last line about a key counts. The list is slow and too simple to be wrong. The last test needs a real server and says so when `SUPER_TEST_REDIS_URL` names none.

### 40.5 Make it yours

1. **Numbers.** Add a command that adds to a number and gives the new one. Because the shard has one owner, it needs nothing else to be safe.
2. **Hits and misses.** Count both in the shard, and let `Count` return them.
3. **Read through.** On a miss, let `get` ask the Redis server and keep the answer.
4. **A bound in bytes.** Limit the size of keys and values instead of their number. `victim` may then have to be called more than once.

### 40.6 Pitfalls

- `store.get(key)` returns `str?`. A missing key and an expired key look the same, and both need the `or`.
- `set` does not wait for the shard, but a `get` from the same task still sees the value: both commands are in the same inbox, one after the other. Between two different keys there is no such promise.
- Write-behind means that the last changes are lost if the program is killed. `close` and then `await` of the writer brings them all to the server.
- When two tasks set one key at the same moment, the shard may see them in one order and Redis in the other. If that matters, let the shard pass on the changes, since it knows the order.

---

## 41. Project 9 — The HTTP Load Tester

How many requests does a server answer in a second, and how long does the slowest user wait? This program sends requests from many tasks at once, measures each of them, and prints how the times are spread. Without an address it starts a server of its own and tests that one.

### 41.1 Architecture

- **`load`** puts a ticket for each request into a channel, starts the workers and joins their reports.
- **`worker`** has a client with its own connection. It takes a ticket, sends a request, measures the time, and takes the next.
- **`Report`** has the time of every answer, and how often each status and each failure occurred.
- **`percentile`, `buckets` and `show`** turn sorted times into the text you read.
- **`main`** reads the options with `std.cli.cmd`.

### 41.2 The complete source

<!-- source: examples/09_http_load_tester/src/main.sr -->

### 41.3 Walkthrough

**Tickets.** `load` sends the numbers `0..requests` into a channel that is large enough for all of them and closes it. The loop `for _ticket in tickets` ends for each worker when none are left. Nobody has to divide the work beforehand, and a worker with slow answers takes fewer tickets.

**Each worker has its own report.** The workers share nothing but the channel. `await` brings the reports back, and `include` adds them up. That way the measuring itself has no lock that could slow it down.

**What counts as an error.** `@client.get(url)` returns a response or an error. A status such as 503 is a response: it has a time, and it is counted under `"503"`. A refused connection or a timeout is an error. It is counted under its message and has no time, because adding the length of a timeout to the times of the answers would say nothing about the server. The number of errors in the first line counts both the failures and the answers with a status of 400 or more.

**Percentiles.** `percentile(times, 99.0)` is the smallest time that at least 99 percent of all times do not exceed. The test does not repeat the formula. It checks the definition: enough times are at or below the value, and too few are below it.

**Doubling buckets.** The histogram has one line for each power of two microseconds. A few lines cover everything from a microsecond to a minute, and the interesting part, the long tail, does not disappear in one large bucket.

**Two streams.** `print` writes the counts, which are the same in each run, to standard output. `eprint` writes the times to standard error. A script can check the first and ignore the second.

### 41.4 Running it

```text
$ super run examples/09_http_load_tester/src/main.sr
1000 requests, 0 errors, by outcome {200: 1000}
1000 answers in 292 ms
50% within 2206 us
90% within 3038 us
99% within 4176 us
100% within 6204 us
     1024 us        11 
     2048 us       400 ################
     4096 us       575 #######################
     8192 us        14 
```

The first line is always the same; the times are from one run and will be different on your machine. A line of the histogram counts the answers below its limit and not below the limit before. For a server of your own, give the options and the address after `--`:

```bash
super run examples/09_http_load_tester/src/main.sr -- -n 5000 -c 20 http://127.0.0.1:8080/
```

```text
$ super test examples/09_http_load_tester
Finished  examples/09_http_load_tester/src/main.sr: 103 assertion(s) passed
Finished  super test: 103 passed, 0 file(s) failed
```

Three of the five tests start a server that knows better than the load tester: it counts the requests it gets, it notes how many it has at the same time, or it does not answer at all. The report has to agree with it.

### 41.5 Make it yours

1. **A fixed rate.** Send a request every so many milliseconds, whether or not the last answer is in, and measure from the time when the request was due.
2. **Other requests.** Add options for the method and for a body.
3. **By time.** Stop after ten seconds instead of after a number of requests.
4. **Requests per second.** Print it, and compare the numbers for 1, 8 and 64 workers.

### 41.6 Pitfalls

- A worker that waits for its answer sends less when the server is slow. The times then look better than what users with a fixed rhythm would see. Item 1 above is the cure.
- Do not test a server and draw conclusions while both run on one busy machine. The numbers above are an example of the output and no measurement of the web server.
- An average hides the slow answers. Look at the 99 percent line first.

---

## 42. Project 10 — The Map-Reduce Engine

Map-reduce is a way to count something in more text than one task should read. Some tasks each count a part of the text (map). The counts are sorted by key, so that all counts of one word end up together (shuffle). Other tasks add them up (reduce). This program counts words and sequences of words in a short story from `assets/`, or in a file of yours.

### 42.1 Architecture

- **`words`** cuts a line into words, and **`sequences`** makes every run of `n` words of them.
- **`map_lines`** counts the sequences in its lines and puts each count into the map of the reducer that is responsible for it.
- **`add_up`** adds the maps that belong to one reducer.
- **`count`** starts the tasks and passes the maps around.
- **`top`** sorts the result.

### 42.2 The complete source

<!-- source: examples/10_mapreduce_kv/src/main.sr -->

### 42.3 Walkthrough

**The text is part of the program.** `embed "assets/lighthouse.txt"` puts the file into the program when it is compiled. The program can run anywhere, and its output is always the same.

**What a word is.** `words` goes through the characters of the line and collects letters, digits and apostrophes, so `o'clock` is one word and `cat--twice` is two. The added space at the end closes the last word. A character that takes more than one byte counts as a letter. That is right for `é` and wrong for a long dash.

**The hash decides.** `fnv1a32(key) % reducers` gives the number of the reducer. Every mapper computes the same number for the same word without asking anyone. This is what makes the reducers independent: no key is ever in the hands of two of them, and at the end their results only have to be put side by side.

**Tasks return values.** There is no shared map and no lock. `spawn map_lines(…)` returns a task, and `await` returns the array of maps. `mapped.map(it[r])` is the shuffle: share `r` of every mapper.

**A fixed order for equal counts.** How many mappers and reducers there are decides the order in which the keys arrive in `counts`. `top` sorts equal counts by the alphabet, so the output does not depend on it.

### 42.4 Running it

```text
$ super run examples/10_mapreduce_kv/src/main.sr
sequences of 1: 316, 94 different
  65  the
  17  keeper
  16  and
  11  was
  9  a
sequences of 2: 298, 177 different
  9  old keeper
  9  the old
  8  the young
  8  young keeper
  6  for the
sequences of 3: 280, 218 different
  9  the old keeper
  8  the young keeper
  6  line for the
  5  climbed the stairs
  4  keeper climbed the
```

Give a file after `--` to count another text.

```text
$ super test examples/10_mapreduce_kv
Finished  examples/10_mapreduce_kv/src/main.sr: 47 assertion(s) passed
Finished  super test: 47 passed, 0 file(s) failed
```

One of the six tests makes a text from known numbers of words, deals them out over seven lines, and wants the numbers back. Another compares 36 combinations of sequence length, mappers and reducers with `plain_count`, a function with one loop, one map and no tasks.

### 42.5 Make it yours

1. **A long text.** Count a book, and measure with `std.sys.time` how many mappers are worth it on your machine.
2. **Other keys.** Count the first letters, or the lengths of the words. Only `sequences` has to change.
3. **Sentences.** Let sequences go on over the end of a line, and stop at a full stop. Think about what a mapper does with the first line of its part.
4. **Skip the small words.** Leave out sequences that consist only of `the`, `a` and `of`.

### 42.6 Pitfalls

- Two tasks must agree about the key. If one mapper kept capital letters, `The` and `the` would go to different reducers and stay two words.
- Splitting by lines is safe here because a sequence never crosses a line. If it could, the parts would have to overlap.
- More tasks than processor cores do not count faster. They only make more maps to add up.

---

## 43. Four windows that declare `Widget`

Examples 27 to 30 are programs with a window: a list of todos and three small games. Each window is a struct that declares the trait `Widget`, which has three methods. `paint` returns a drawing as text, one shape per line. `hit` tells whether a point is inside. `measure` tells how wide the thing wants to be. Because a drawing is text, the tests can look at it without opening a window.

### 43.1 `examples/27_gui_todo`

`TodoApp` keeps its list in a SQLite file: `todos.db`, or the file named by the environment variable `TODO_DB`. The first test uses `":memory:"`, a database that is gone when the program ends. `open` creates the table if there is none. `add` refuses an empty title and puts `Title required` into `notice`. `toggle` and `remove` say whether there was such a todo. `set_filter` takes `all`, `open` or `done`, and `shown` asks the database for the matching lines.

`screen` builds a tree of `std.gui` controls: a title bar, buttons for the filters, a field, an Add button, a badge with the number of todos, one button for each todo, and a message when `notice` is set. `paint` returns the drawing of this tree. The second test closes the file, opens it again and finds the same list, including a title that contains SQL: the title goes to the database as a parameter, so it stays a title.

```text
$ super test examples/27_gui_todo/src/main.sr
Finished  examples/27_gui_todo/src/main.sr: 19 assertion(s) passed
Finished  super test: 19 passed, 0 file(s) failed
```

### 43.2 `examples/28_gui_breakout`

`Breakout` has the position of the paddle, the position and speed of the ball, the number of bricks left, and the name of the last sound. `tick` moves the ball. A wall or the paddle turns it around and sets the sound `bounce`. At the top it takes away one brick and sets `break`. `paint` draws the ball and the row of bricks as `Sprite` values, and adds a line such as `sound bounce 80` when there is a sound.

```text
$ super test examples/28_gui_breakout/src/main.sr
Finished  examples/28_gui_breakout/src/main.sr: 11 assertion(s) passed
Finished  super test: 11 passed, 0 file(s) failed
```

### 43.3 `examples/29_gui_invaders`

`Invaders` has a row of aliens that moves to the right and starts over, a player, and one shot. `fire` starts the shot with the sound `shot`. Each `tick` moves it up, and when it reaches the row, one alien is gone and the sound is `hit`. The row is one sprite, 14 units wide for each alien.

```text
$ super test examples/29_gui_invaders/src/main.sr
Finished  examples/29_gui_invaders/src/main.sr: 10 assertion(s) passed
Finished  super test: 10 passed, 0 file(s) failed
```

### 43.4 `examples/30_gui_snake`

`Snake` moves its head by `dir_x` and `dir_y` at each `tick`. On the food, `body` grows by one and the sound is `eat`. Outside the field, `alive` becomes false and the sound is `dead`; after that, `tick` changes nothing and returns `dead`.

```text
$ super test examples/30_gui_snake/src/main.sr
Finished  examples/30_gui_snake/src/main.sr: 14 assertion(s) passed
Finished  super test: 14 passed, 0 file(s) failed
```

### 43.5 What the four have in common

`+Snake: Widget = { … }` makes the compiler check the three methods, as chapter 9 shows for other traits. Everything else, such as `add`, `tick` or `fire`, is an ordinary method, and that is where the rules of the program are. `main` only opens the window, passes on keys and clicks, and shows the drawing until the window closes. So the rules can be tested without a window, and the loop has little in it that could be wrong.

The games give their drawing to the window, which paints it. The todo program gives it the description of its controls, and the system shows its own buttons and fields: GTK 4 on Linux, Win32 on Windows, Cocoa on macOS. "Interfaces" in Part III has the details, and the values of `SUPER_GUI`.

---

# Part VI — Reference

## The example cross-index

The table lists thirty-three programs from `examples/`. The first ten are the flagship projects of Part V. Of the next ten, 14, 15, 16, 19 and 20 are servers that `main` starts and talks to over a local connection, 17 is a pipeline over log text, and 11, 12, 13 and 18 are short simulations. Programs 21 through 26 are interface programs: two command-line tools, two terminal screens, and two desktop layouts. Programs 27 through 30, walked in Chapter 43, are a sqlite todo desk and three desktop games. Program 32 is a small backend that keeps its data in a database. Program 43 is a compiler for Super, written in Super, that compiles itself. Each one is a **Pod**, described by its `Pod.toml`. Source lives in `src/`, files you embed live in `assets/`, and `super build` writes `target/<profile>/`. `super test examples/21_cli_ledger` and `super run examples/21_cli_ledger` both find `src/main.sr` from the Pod manifest. A type declares a trait inline, in the same place a binding declares its type: `+TodoApp: Widget = { … }`. The compiler checks that declaration with `E0203`.

| # | Directory | What it builds | Library modules | Test blocks | Assertions |
|---|---|---|---|---|---|
| 01 | `01_space_shooter` | Terminal arcade shooter on an ECS world that survives hot reload | `std.game.ecs`, `std.math.rand`, `std.tui`, `std.cli.cmd` | 8 | 274 |
| 02 | `02_task_api` | Four-module task API: SQLite, Argon2id hashes, signed tokens | `std.net.http`, `std.db.sqlite`, `std.sec.jwt`, `std.sec.crypto`, `std.cli.cmd` | 12 | 67 |
| 03 | `03_log_analyzer` | A million log lines counted by sixteen workers | `std.core.str`, `std.math.rand`, `std.io.fs`, `std.cli.cmd` | 4 | 40 |
| 04 | `04_roguelike_dungeon` | BSP rooms, lines of sight, rats that hunt with A\* | `std.game.ai`, `std.math.rand`, `std.tui`, `std.cli.cmd` | 10 | 8497 |
| 05 | `05_tower_defense` | 50 000 creeps, towers that aim through a spatial grid, shells, gold | `std.math.noise`, `std.math.rand`, `std.cli.cmd` | 8 | 6715 |
| 06 | `06_physics_sandbox` | Discs with bounce, friction and spin, a quadtree, parallel integration | `std.math.core`, `std.math.rand` | 8 | 1262 |
| 07 | `07_realtime_chat_broker` | Chat server: rooms over WebSocket, presence, heartbeats, a limit for slow clients | `std.net.http`, `std.net.ws`, `std.fmt.json`, `std.sys.cli`, `std.sys.signal`, `std.sys.time` | 6 | 22 |
| 08 | `08_kv_cache_engine` | Cache with one task per shard, expiry, a size bound and write-behind to Redis | `std.db.redis`, `std.sec.hash`, `std.math.rand`, `std.sys.env`, `std.sys.time` | 7 | 3296 (3299 with a Redis) |
| 09 | `09_http_load_tester` | HTTP load tester with measured latencies, percentiles and a histogram | `std.net.http`, `std.cli.cmd`, `std.core.str`, `std.io.stdio`, `std.math.core`, `std.math.rand`, `std.sys.signal`, `std.sys.time` | 5 | 103 |
| 10 | `10_mapreduce_kv` | Counts words and word sequences of a text with mappers and reducers | `std.core.str`, `std.sec.hash`, `std.sys.cli`, `std.sys.fs` | 6 | 47 |
| 11 | `11_voxel_raycast` | Rays that walk through a voxel grid in short steps, scan lines in parallel | `std.math.core` | 1 | 2 |
| 12 | `12_boids_flocking` | Fixed-capacity flocking with speed limiting | `std.math.core` | 1 | 1 |
| 13 | `13_multiplayer_tick` | Authoritative 60 Hz fixed-timestep server skeleton | `std.math.core` | 3 | 8 |
| 14 | `14_tcp_message_broker` | Message broker over TCP: length-prefixed binary frames, topics | `std.net.tcp`, `std.io.socket`, `std.core.bytes`, `std.core.str`, `std.sys.cli`, `std.sys.signal` | 5 | 40 |
| 15 | `15_http_radix_framework` | HTTP router on a radix tree with parameters, wildcards, 404 and 405 | `std.net.http`, `std.core.str`, `std.math.rand`, `std.sys.cli`, `std.sys.signal` | 4 | 1854 |
| 16 | `16_resp_lru_cache` | Cache server that speaks RESP, with a hash index and a linked list for O(1) eviction | `std.net.tcp`, `std.db.redis`, `std.core.bytes`, `std.core.str`, `std.math.rand`, `std.sys.cli`, `std.sys.signal`, `std.sys.time` | 5 | 3183 |
| 17 | `17_log_ingest_pipeline` | Log pipeline: blocks of text, workers that parse and count, bounded memory | `std.core.str`, `std.io.stdio`, `std.sys.cli` | 3 | 25 |
| 18 | `18_rigidbody_sandbox` | Fixed-timestep structure-of-arrays rigid bodies and contacts | `std.game.physics2d`, `std.math.core` | 4 | 7 |
| 19 | `19_ws_multiroom_chat` | Chat in many rooms over one WebSocket, with numbered messages and replay | `std.net.http`, `std.net.ws`, `std.core.bytes`, `std.sys.cli`, `std.sys.signal` | 4 | 145 |
| 20 | `20_game_server_ws_sync` | Game server: 60 steps a second, snapshots over WebSocket, prediction in the client | `std.net.http`, `std.net.ws`, `std.core.bytes`, `std.core.str`, `std.math.rand`, `std.sys.cli`, `std.sys.signal`, `std.sys.time` | 5 | 628 |
| 21 | `21_cli_ledger` | Account ledger. `discount` is a method; the book parses the command | `std.cli.cmd` | 3 | 9 |
| 22 | `22_cli_ship` | Release planner. `Release.tag` and `Ship.plan` read flags and a subcommand | `std.cli.cmd` | 3 | 10 |
| 23 | `23_tui_ops` | Operations board. Each service names its status; the board only draws | `std.tui` | 2 | 8 |
| 24 | `24_tui_inbox` | Inbox. A note builds its title; the screen shows the selected note | `std.tui` | 2 | 6 |
| 25 | `25_gui_studio` | Recording desk. A take captions itself; the window paints the controls | `std.gui` | 4 | 10 |
| 26 | `26_gui_atlas` | Coastal atlas. A pin captions itself and knows which pins are near | `std.gui` | 2 | 7 |
| 27 | `27_gui_todo` | Todo desk. Rows live in a SQLite file; the window declares `Widget` | `std.gui`, `std.db.sqlite` | 3 | 19 |
| 28 | `28_gui_breakout` | Breakout. A sprite ball, bricks, and bounce cues | `std.game.fx` | 2 | 11 |
| 29 | `29_gui_invaders` | Invaders. Stepping aliens, a shot, and a hit cue | `std.game.fx` | 2 | 10 |
| 30 | `30_gui_snake` | Snake. Eating grows the body; a wall ends the run | `std.game.fx` | 2 | 14 |
| 32 | `32_notes_api` | Notes API on a SQLite file, or on PostgreSQL through `DATABASE_URL`, with migrations | `std.net.http`, `std.db.sqlite`, `std.db.postgres`, `std.db.migrate` | 2 | 12 (22 with a PostgreSQL) |
| 43 | `43_super_in_super` | A compiler from Super to C and the tools around it, written in Super. It compiles itself | `std.core.str`, `std.sys.fs`, `std.sys.proc` | 74 | 706 |
| 44 | `44_bare_metal` | A program without an operating system that finds the devices of its machine | `std.sys.mem`, `std.sys.time` | 1 | 3 |

Every program in the table passes `super test`. The interface programs call methods on the value (`@acct.discount(10.0)`, `api.status()`, `rel.tag()`), and the command, screen, or window is another value that asks them.

### How to choose where to start

- **Learning the language:** read 11 (one function, one test), then 12 and 13.
- **Backend work:** 02 first, then 32 (migrations and PostgreSQL), 15 (routing) and 16 (caching), and 09 for load.
- **Game work:** 01, then 13 (fixed timestep), 18 (physics), 20 (netcode), and 28–30 for a window, sprites, and sound cues.
- **Protocols:** 14 (binary frames over TCP), 16 (RESP), and 07, 19 and 20 (WebSocket).
- **Data pipelines:** 03 and 17, then 10.
- **Interfaces:** 21 and 22 for the command line, 23 and 24 for the terminal, 25 and 26 for a window, and 27 for a sqlite desk that declares `Widget`.

---

<!-- part: law_verify.md -->

## Appendix A — The `super` Command-Line Reference

`super` is one program that creates packages, checks, runs, tests, builds, formats and documents them. `super help` lists the commands, and `super help build` explains one of them with all its options.

### A.1 The command map

| Command | What it does |
|---|---|
| `super new NAME` | Creates a Pod in a new directory (`--bin`, `--lib` or `--macro`) |
| `super init` | Makes the current directory a Pod |
| `super run [FILE] [-- ARGS]` (`r`) | Runs a program in the VM. `--watch` reloads it on every change, `--jit` runs a native build of it |
| `super check [FILE]` (`c`) | Reports mistakes without running anything |
| `super test [PATH]` | Runs the `test` blocks of a file or directory. `--native` compiles them to C first; `-f`, `--failed`, `--all`, `--list` and `--slowest` choose and measure tests |
| `super verify [FILE]` (`v`) | Checks the laws (see "Laws and proofs") |
| `super uses [PATH]` | Prints what each function may touch outside of the program |
| `super build [FILE]` (`b`) | Builds a native program |
| `super emit-c [FILE]` | Writes the C of a program and does not compile it |
| `super targets` (`triples`) | Lists the systems for which `super build` can build |
| `super fmt [PATHS]` | Formats source files. `--check` only lists the files that would change |
| `super lint [PATHS]` | Looks for names and habits that make code harder to read |
| `super doc [PATH]` | Prints the `///` comments as Markdown |
| `super add`, `super remove` | Adds or removes a dependency in `Pod.toml` |
| `super fetch`, `super update` | Gets the dependencies and writes `Pod.lock` |
| `super vendor` | Copies the dependencies into `vendor/` |
| `super pod pack`, `extract`, `verify` | Writes and reads a `.pod` archive |
| `super publish` | Copies the Pod into the registry on your disk (`~/.super/registry`) |
| `super install [PATH]` (`i`) | Builds for release and puts the program on your `PATH` |
| `super uninstall [NAME]` (`u`) | Removes a program that `super install` put there |
| `super list` (`installed`), `super which [NAME]` | Shows the installed programs, or where one is |
| `super clean [PATH]` | Removes what was built |
| `super disasm FILE` | Prints the bytecode. `--jit` adds the machine code of the JIT |
| `super bindgen FILE --out HEADER` | Writes a C header for the exported functions |
| `super completions SHELL` | Prints a completion script for `bash`, `elvish`, `fish`, `powershell` or `zsh` |
| `super lsp` | The language server for editors |
| `super mcp` | A knowledge server for coding agents |
| `super bench` | Times two programs, in the VM and as native code |

`super --version` prints `super 0.1.0`.

`run`, `check`, `verify`, `build` and `emit-c` work without a file name inside a Pod: they look for `Pod.toml` in this directory and those above it, get the dependencies, and take the entry file of the Pod.

### A.2 `new` and `init`

```bash
super new hello
cd hello
super run
```

This prints `Hello from Super!`. `super new` has created:

```text
hello/
  Pod.toml
  .gitignore
  assets/
  src/
    main.sr
```

A library (`--lib`) has `src/lib.sr` instead of `src/main.sr`, and a library of compile-time code (`--macro`) has `src/macros.sr`. `assets/` is for files that the program includes with `embed`. `.gitignore` excludes `target/` and `vendor/`.

`super init` does the same in the current directory, with the same options.

`Pod.toml` starts like this:

```toml
[pod]
name = "hello"
version = "0.1.0"
kind = "bin"

[build]
profile = "dev"
backend = "c23"
mode = "aot"
```

After that come the settings of the five profiles (A.4), and sections for laws, features and dependencies.

### A.3 `check`, `test` and `run`

`super check` finds all mistakes that the compiler can find without running the program. Then it hands the C that `super build` would compile to the C compiler for a syntax check. Editors show the same messages through `super lsp`.

`super test` takes a file or a directory; without either it takes the current directory. It runs every `test` block it finds and prints a line for each file and one at the end:

```text
Finished  ./main.sr: 19 assertion(s) passed
Finished  super test: 19 passed, 0 file(s) failed
```

The first number counts assertions, the second one files. When an assertion fails, its test ends with the values, the place and the name of the test, and the next one runs. A file that does not compile counts as failed. The exit status is 0 only when no file failed.

| Option | Runs |
|---|---|
| `-f TEXT`, `--filter TEXT` | the tests whose name contains the text |
| `--failed` | the tests that failed the last time under this path |
| `--all` | all, also those of files that passed and did not change since |
| `--list` | none, and names them |
| `--slowest N` | all, and shows the N that took the longest |

`super test --native` compiles the tests to C with the `test` profile and runs that, which is worth doing before you ship a native program.

`super run` runs the program in the VM, which compiles hot code while it runs (chapter 15). What follows `--` goes to the program:

```bash
super run src/main.sr -- report --month 5
```

With `--watch` the command stays, and gives the running program its new code whenever a source file changes; `state` keeps its values. With `--jit` it builds a native program through C, keeps it for the next time, and runs it. In spite of the name, this has nothing to do with the JIT of the VM, which needs no option. The rows called "SuperJit" in the benchmark tables were measured with `super run --jit`.

### A.4 `build`

```bash
super build                                  # the Pod, profile dev
super build -r                               # the Pod, profile release
super build -r src/main.sr -o dist/app       # one file, and where to put the result
super build --target aarch64-unknown-linux-gnu
```

`super build` translates the program to C and calls the C compiler, `cc` unless you choose another one. GCC works from version 13 on and Clang from version 18 on, which includes the one of Xcode 16.3; Super asks the compiler which of the two it is and picks the options that it knows. The result of a Pod goes to `target/<profile>/<name>`, that of a file outside a Pod to `target/<file name>`, unless `-o` says otherwise. With `--target` it goes to `target/<triple>/<profile>/`.

The last line of the output names the form of the program:

- `[aot c23]`: C, linked with the runtime library where the program needs it, for example for a database or HTTPS;
- `[vm: …]`: the program uses channels, `shared` cells or tasks that wait for input or output. These need the scheduler of the VM, so the file contains the VM and the bytecode. The line gives the reason. The program is still one file that runs without `super`.

A profile is a set of compiler options:

| Profile | How to ask for it | Options for the C compiler | Tests |
|---|---|---|---|
| `dev` | nothing, or `-d` | `-O0 -g` | kept |
| `test` | `super test --native`, `--profile test` | `-O2 -g -march=native` | kept |
| `release` | `-r` | `-O3 -flto -march=native -funroll-loops -fomit-frame-pointer -s` and a few more | removed |
| `size` | `--profile size` | `-Os -flto -s`, and unused sections are removed | removed |
| `fast` | `--profile fast` | `release` plus `-ffast-math` | removed |

`release` is the fastest profile whose floats give the same results as the VM. In `fast`, the C compiler may reorder additions and assume that there is no NaN and no infinity.

`-march=native` means: for the processor of this machine. For a program that runs on other machines, add `--target-cpu generic`.

**Without an operating system.** Some targets have no system below the program, and the program brings everything itself: how it starts, its heap, its mathematics and its output through the serial port.

```bash
cd examples/44_bare_metal
super build --release --target riscv64gc-unknown-none-elf
qemu-system-riscv64 -M virt -bios none -nographic -kernel target/riscv64gc-unknown-none-elf/release/44_bare_metal.elf
```

`x86_64-unknown-none`, `aarch64-unknown-none`, `riscv32imac-unknown-none-elf` and three for Cortex-M (`thumbv7em-none-eabihf` and its relatives) work the same way. Texts, lists, maps, closures and errors are those of any other program, and a stack that is full ends with a message there too. Files, sockets, channels and the like need a system; the compiler says so and names them. `std.sys.mem` reaches the registers of the devices, `link-args = ["-Wl,--defsym=super_ram_size=64M"]` under `[target.<triple>]` says how much memory the machine has, and a C file named in `link-args` replaces `super_bare_write` and its relatives for another board. SPEC §6.2 has the details.

`[build] profile` in `Pod.toml` changes the default, `[profile.release]` changes the settings of one profile, and an option on the command line wins over both. `-r` cannot be combined with `-d` or `--profile`.

| Option | Meaning |
|---|---|
| `-r`, `--release`; `-d`, `--debug`, `--dev` | The profile `release` or `dev` |
| `--profile NAME` | `dev`, `test`, `release`, `size` or `fast` |
| `-O LEVEL`, `--opt LEVEL` | `0`, `1`, `2`, `3`, `s`, `z`, `g` or `fast` |
| `--lto MODE` | `off`, `thin` or `fat`; without a mode, `thin` |
| `-s`, `--strip`; `--no-strip` | Remove or keep the symbols |
| `-g`, `--debug-info` | Debug information for the C compiler |
| `--fast-math`, `--no-fast-math` | Floats without or with the exact rules |
| `--target TRIPLE` | Another system; `super targets` lists them |
| `--target-cpu CPU`, `--march CPU` | `native`, `generic` or the name of a processor |
| `--static`, `--no-static` | Link the C library into the program, or not. Without either, release builds on Linux do where the program needs nothing else of the system |
| `--shared` | Build a shared library |
| `--link-arg ARG` | One more argument for the linker; can be repeated |
| `--features LIST`, `--all-features`, `--no-default-features` | Which features of the Pod are on |
| `-o PATH`, `--out PATH` | Where the result goes |
| `--cc-bin BIN` | The C compiler to call |
| `--std STD` | The C standard (`c23` unless you change it) |
| `--emit-c`, `--out-c PATH` | Write the C and stop; the path for the C file |
| `--keep-c`, `--no-keep-c` | Keep the C files next to the result, or delete them |
| `--codegen-units MODE` | `incremental` (several C files) or `single` (one) |
| `--outline-stmt-threshold N` | Split C functions longer than `N` statements; `0` never does |
| `--mode MODE` | `aot` for a native program, `bytecode` for a file that `super run` can run |
| `--backend NAME` | `c23` or `vm` |
| `--c`, `--c23`, `--cc` | Ask for what `super build` does anyway; kept for older scripts |

`jit` is accepted for `--mode` and `--backend` too, and means a native program.

> **Compare the two.** The VM and the native program are meant to print the same thing. Before you ship, run both on the same input and compare. If they differ and the profile is not `fast`, you have found a bug in Super: please report it with the program.

### A.5 `install`, `uninstall`, `list`, `which` and `clean`

`super install` builds the Pod in the `release` profile and copies the program to a directory of yours:

```bash
super install
hello
super which
super uninstall
```

It takes the first of these: `--bin-dir DIR`; the environment variable `SUPER_INSTALL_DIR`; whichever of `~/.local/bin`, `~/bin` and `~/.cargo/bin` is on your `PATH`; and otherwise `~/.local/bin`, which it creates and adds to the `PATH` for new terminals. Installing again replaces the old version. A file that Super did not put there is replaced only with `--force`.

`super list` prints name, version, program and Pod of everything installed. `super which hello` prints the path and nothing else. `super uninstall` removes the program.

`super clean` removes `target/`. `-d` removes only the debug builds and `-r` only the release builds.

In a workspace, `install`, `test` and `clean` work on all members. Libraries are not installed.

```toml
[workspace]
members = ["app", "tool"]
```

### A.6 `fmt` and `lint`

`super fmt` indents by four spaces for each open brace and removes extra blank lines. Formatting a file twice changes nothing the second time. In a build on a server, use `super fmt --check .`, which changes nothing and ends with status 1 when a file needs formatting. `super fmt -` reads a program from standard input and writes it to standard output.

`super lint` knows eight rules:

| Rule | What it reports |
|---|---|
| S001 naming | types and variants are UpperCamelCase; functions, fields, and params are snake_case |
| S002 stutter | an exported name repeats its module name |
| S003 unused | a private item is never referenced in its module |
| S004 shadowing | a closure parameter or loop/pattern binding hides an enclosing local |
| S005 missing-law | a public stdlib module declares no `#law` |
| S006 needless-mut | an `@` parameter or receiver is never mutated |
| S007 redundant-plus | `+` on a struct member is redundant (members are public by default) |
| S008 redundant-pun | `name: name` in a struct or record literal can be punned to `name` |

`super lint --fix` corrects S007 and S008 by itself. A `[lint]` table in `Pod.toml`, or in the file after `--config`, changes the rules for a project.

### A.7 `doc`

`super doc` prints the comments that start with `///` above exported declarations. From this file, `numbers.sr`:

```super
/// Doubles a number.
+twice(x: i64) : i64 => x * 2

test "twice" {
    assert_eq(twice(4), 8)
}
```

it makes:

```markdown
# API documentation

## `numbers.sr`

### `twice(x: i64) : i64 => x * 2`

Doubles a number.
```

### A.8 Dependencies

A dependency is a directory, a Git repository, or a version from the registry on your disk.

```bash
super add ../textkit
super add github:acme/router@v1.4.0
super add https://github.com/acme/codec.git
```

The first command writes this into `Pod.toml`:

```toml
[dependencies.textkit]
path = "../textkit"
```

For a version from the registry, write `textkit = "0.1.0"` under `[dependencies]`.

`super add` and `super remove` write `Pod.toml` anew, and comments in it are lost. If you want to keep them, edit the file by hand.

`super fetch` gets the dependencies, and their dependencies, and writes `Pod.lock`:

```toml
version = 1

[[package]]
name = "textkit"
source = "path+../textkit"
```

For a Git repository the entry has the commit too, and later calls use exactly that commit. `super update` looks for newer ones. Commit `Pod.lock` for a program. `super vendor` copies all dependencies into `vendor/`.

`super pod pack` writes the Pod into one compressed file, `target/<name>-<version>.pod`, after it has tested the unpacked copy. `super publish` copies the Pod into `~/.super/registry`, from where your other projects can use it by version. There is no registry on the internet yet.

### A.9 `disasm`, `bindgen` and `bench`

`super disasm FILE` prints the bytecode after optimization, one function after another. With `--jit` it adds the machine code and says for each remaining function what keeps it in the VM. It is the quickest way to learn why a loop is not compiled.

`super bindgen FILE --out numbers.h` writes a C header for a C or C++ program that contains the Super engine (`super.h`); see `examples/interop_c`. It has the exported constants, the structs and sums as C types, and a typed function for each exported function:

```c
int64_t half = 0;
if (super_numbers_half(engine, 7, &half) != 0) {
    puts(super_last_error(engine)); /* 7 is odd */
}
```

Numbers, bools, texts, structs and sums cross by value. A text that Super returns is valid until the next call of that engine, and `none` is `NULL`. A function with a list, a map or a function value in its signature gets a comment instead; share numbers in bulk with `super_bind_slice_ex`. A number that does not fit the C type, such as 300 for a `u8`, is an error of the call. A host function may call Super functions itself.

`super bench` compiles and times two Super programs, a loop over 100,000 moving entities and orders sent to an HTTP server as JSON, in the VM and as native code. It tells you nothing about your own program; for that, measure a release build.

### A.10 Shells, editors and agents

```bash
super completions bash > ~/.local/share/bash-completion/completions/super
super completions zsh  > ~/.zfunc/_super
super completions fish > ~/.config/fish/completions/super.fish
```

`super lsp` talks to an editor over standard input and output. It shows mistakes while you type, types and documentation under the pointer, completion, parameter help and inlay hints; it formats, and colors names by their meaning. It finds the definition and all uses of a name in every file of the Pod, and renames them together, inside texts and in the files with laws too. When a new name would break the program, it refuses and says why. Fields, methods and variants cannot be renamed yet. `editors/README.md` shows the setup for VS Code, Zed, Neovim and Helix.

`super mcp` is for coding agents that speak the Model Context Protocol. Register the command `super` with the argument `mcp`. The agent can then search the language features, the examples and the standard library, and run `super verify`.

### A.11 Environment variables

| Variable | Effect |
|---|---|
| `SUPER_HOME` | Where Super keeps its library, cache and registry (`~/.super`) |
| `SUPER_STD`, `SUPER_STDLIB` | Use the standard library in this directory |
| `SUPER_JIT=off` | The VM compiles nothing |
| `SUPER_JIT_THRESHOLD=N` | The VM compiles after `N` calls or rounds |
| `SUPER_DENY_UNUSED=1` | Unused variables and parameters are errors in every command |
| `SUPER_INSTALL_DIR` | Where `super install` puts programs |
| `SUPER_DATA_DIR` | Where the list of installed programs is |
| `SUPER_GUI` | Which kind of window a program opens (Part III) |
| `NO_COLOR`, `FORCE_COLOR` | Messages without or with colors |

### A.12 A release script

This script stops at the first failure:

```bash
#!/usr/bin/env bash
set -euo pipefail

super fmt --check .
super check
super verify
super test .
super test --native .
super build --release -o dist/app

diff <(super run) <(./dist/app)
```

The last line compares what the VM and the native program print.

---

## Appendix B — Diagnostic Codes E0001 to E0505

Every message of the compiler has a code that never changes its meaning, so you can search for it. A message has five parts: the code and the text, the file with line and column, the source line, carets under the place, and often a `help:` line with a suggestion. Fix the first message first; later ones are often consequences of it.

| Code | About | Meaning |
|---|---|---|
| E0001 | Syntax | The text is not a Super program at this place; also a `use` of a module that does not exist |
| E0101 | Name | Undefined name or type, or a method that the type of the value does not have |
| E0102 | Module | `module.name` without the `use` for the module, or a bare name that two imported modules export |
| E0103 | Member | Unknown field |
| E0104 | Visibility | A private field, function, constant or type is used outside its module |
| E0201 | Type | Two known types that do not fit; a wrong number of arguments; a missing field; a path without the declared result; a constant that breaks the condition of its type |
| E0202 | Type | A value that may be absent (`T?`, `T!`) where a `T` is needed; a `when` that does not cover all variants |
| E0203 | Trait | A type declares a trait and does not satisfy it; a generic function or type is used, and nothing shows for which type |
| E0204 | Trait | A method looks like that of a language trait, but the type does not declare the trait |
| E0205 | Functions | The argument types do not decide which of several functions of one name is meant |
| E0206 | Name | A name is defined twice: two functions with the same parameter types, two types, values, fields, variants, parameters, or entries of a literal |
| E0301 | Mutation | `@` is missing where a value is changed in place |
| E0302 | Tasks | Two tasks of one `scope` get `@` access to the same variable, or a task changes a `state` |
| E0303 | Unused | A local variable is never read |
| E0304 | Unused | A parameter is never read |
| E0305 | Unused | An import is never used |
| E0306 | Mutation | A change that would be lost: to a captured copy, or to the list of a `for @` loop |
| E0307 | Type | The error of a call that may fail is ignored (warning) |
| E0308 | Type | A list of small numbers is converted before and after a call (warning) |
| E0309 | Type | `or` after a value that is never missing |
| E0401 | Lifetime | A function returns or stores the place of a `state` |
| E0501 | Compile time | A `#` check or compile-time code failed |
| E0502 | Laws | `super verify` found inputs that break a `#law` |
| E0503 | Laws | A law could not be established, or a `#proof` is not one |
| E0601 | Services | A function uses more than its `#uses(…)` allows, or a dependency more than `uses` in `Pod.toml` |
| E0504 | Benchmarks | A program of Super's own benchmark suite uses `host` |
| E0505 | Benchmarks | The runtime of Super has a function made for one benchmark |
| T001 to T004 | Templates | Mistakes in a template of `std.html.template` |

All output below comes from `super check`, or from `super verify` for the laws. Each corrected program passes.

### E0001 — Syntax

The carets are under the first word that does not fit. The mistake itself is usually just before it.

```super
// super check: error[E0001]: expected `)` near `print`
+main() {
    total = (1 + 2
    print("{total}")
}
```

```text
error[E0001]: expected `)` near `print`
 --> main.sr:4:5
  |
4 |     print("{total}")
  |     ^^^^^
```

Corrected:

```super
+main() {
    total = (1 + 2)
    print("{total}")   // 3
}
```

A module that cannot be found has the same code: `cannot resolve module`, followed by its name.

### E0101 — Undefined name

Check the spelling, or import the module that has the name.

```super
// super check: error[E0101]: undefined name `subtotal`
+main() {
    total = subtotal + 1
    print("{total}")
}
```

```text
error[E0101]: undefined name `subtotal`
 --> main.sr:3:13
  |
3 |     total = subtotal + 1
  |             ^^^^^^^^
  = help: check spelling, or import it with `use std.…` if it lives in the standard library
```

Corrected:

```super
+main() {
    subtotal = 41
    total = subtotal + 1
    print("{total}")   // 42
}
```

### E0102 — Module not imported, or a name from two modules

```super
// super check: error[E0102]: `http` is not in scope
+main() {
    res = http.ok("pong")
    print("{res.status}")
}
```

```text
error[E0102]: `http` is not in scope
 --> main.sr:3:11
  |
3 |     res = http.ok("pong")
  |           ^^^^
  = help: add `use std.net.http` at the top of this file
```

Corrected:

```super
use std.net.http

+main() {
    res = http.ok("pong")
    print("{res.status}")   // 200
}
```

The same error, with the message `` `name` is not imported``, stands where a file uses a name that another module of the program exports, but that it does not import itself. The help shows the `use` line that is missing.

When two imported modules export the same name, write the module in front of it. Chapter 15 has an example.

### E0103 — Unknown field

```super
// super check: error[E0103]: unknown field `email` on `User`
+User = {
    id: i64
    name: str
}

+main() {
    u = User{id: 1, name: "Amina"}
    print(u.email)
}
```

```text
error[E0103]: unknown field `email` on `User`
 --> main.sr:9:11
  |
9 |     print(u.email)
  |           ^^^^^^^
  = help: its fields are `id`, `name`
```

Corrected:

```super
+User = {
    id: i64
    name: str
    email: str = ""
}

+main() {
    u = User{id: 1, name: "Amina", email: "amina@example.com"}
    print(u.email)   // amina@example.com
}
```

### E0104 — Private

A field with `-` can be used only in its own file. So can a function, constant or type without `+`. The struct is in `models.sr`:

```super
// models.sr
+Account = {
    id: i64
    -token: str = "internal"
}
```

and this is `main.sr`:

```super
// main.sr, next to models.sr
// super check: error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
use models.{Account}

+main() {
    a = Account{id: 1}
    print(a.token)
}
```

```text
error[E0104]: field 'token' on 'Account' is file-private (marked with '-')
 --> main.sr:7:11
  |
7 |     print(a.token)
  |           ^^^^^^^
  = help: private fields are visible only in this module and `test` blocks; see the struct declaration
```

Use the public fields, or give the struct a method that returns what others may see.

### E0201 — Types that do not fit

```super
// super check: error[E0201]: expected `i64`, found `str`
+double(x: i64) : i64 => x * 2

+main() {
    print(double("text"))
}
```

```text
error[E0201]: expected `i64`, found `str`
 --> main.sr:5:18
  |
5 |     print(double("text"))
  |                  ^^^^^^
  = help: text is not converted by itself; parse it, as in `parse_int(text) or 0`
```

Corrected:

```super
+double(x: i64) : i64 => x * 2

+main() {
    print(double(21))   // 42
}
```

The same code reports a function that does not give its result on every path. `sign` has no result for zero:

```super
// super check: error[E0201]: expected `i64`, but this gives no value
+sign(x: i64) : i64 {
    if x > 0 { return 1 }
    if x < 0 { return -1 }
}

+main() { print(sign(0)) }
```

```text
error[E0201]: expected `i64`, but this gives no value
 --> main.sr:4:5
  |
4 |     if x < 0 { return -1 }
  |     ^^^^^^^^^^^^^^^^^^^^^^
  = help: give a `i64` on every path, or leave with `return`, `fail` or `panic`
```

Corrected:

```super
+sign(x: i64) : i64 {
    if x > 0 { return 1 }
    if x < 0 { return -1 }
    0
}

+main() { print(sign(0)) }   // 0
```

### E0202 — A value that may be absent

`find_port` returns `i64?`, and `port` is an `i64`.

```super
// super check: error[E0202]: expected `i64`, found `i64?` (optional value)
+find_port(name: str) : i64? => if name == "http" { 80 } else { none }

+main() {
    port: i64 = find_port("custom")
    print("{port}")
}
```

```text
error[E0202]: expected `i64`, found `i64?` (optional value)
 --> main.sr:5:17
  |
5 |     port: i64 = find_port("custom")
  |                 ^^^^^^^^^^^^^^^^^^^
  = help: unwrap with `or <default>` or `or { … }` before using the `i64` value
```

Corrected:

```super
+find_port(name: str) : i64? => if name == "http" { 80 } else { none }

+main() {
    port: i64 = find_port("custom") or 3000
    print("{port}")   // 3000
}
```

A `when` over a sum type that forgets a variant is E0202 as well:

```super
// super check: error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}

+label(s: Status) : str {
    when s {
        Status.Pending => "pending"
        Status.Paid { amount } => "paid {amount}"
    }
}

+main() { print(label(Status.Paid(2.5))) }
```

```text
error[E0202]: non-exhaustive `when` on sum type; missing `Failed`
 --> main.sr:9:5
  |
9 |     when s {
  |     ^^^^^^^^
  = help: cover every variant, or add an `else => …` arm
```

Add the missing arm, or an `else`.

### E0203 — A trait that is not satisfied

A type that names a trait must have all its methods, with the same number of parameters, the same `@`, and the same types.

```super
// super check: error[E0203]: `Square` does not satisfy `Shape`: missing `area`
+Shape = trait {
    area(self) : f64
}

+Square: Shape = {
    side: f64 = 1.0
}

+main() { print(Square{}.side) }
```

```text
error[E0203]: `Square` does not satisfy `Shape`: missing `area`
 --> main.sr:6:2
  |
6 | +Square: Shape = {
  |  ^^^^^^^^^^^^^^^^^
  = help: add `+area(self) : f64`
```

Corrected:

```super
+Shape = trait {
    area(self) : f64
}

+Square: Shape = {
    side: f64 = 1.0

    area(self) : f64 => self.side * self.side
}

+main() { print(Square{side: 3.0}.area()) }   // 9
```

### E0204 — A language trait that is not declared

`==`, `+`, `"{…}"` and other parts of the language call methods such as `eq`, `add` and `display`, but only of a type that declares the trait. A method with the name and the signature of such a trait, without the declaration, is probably a mistake: `==` would not call it.

```super
// super check: error[E0204]: `Point.eq` implements `Eq` but `Point` does not declare it
+Point = {
    x: i64
    y: i64

    eq(self, other: Point) : bool => self.x == other.x
}

+main() { print(Point{x: 1, y: 2} == Point{x: 1, y: 3}) }
```

```text
error[E0204]: `Point.eq` implements `Eq` but `Point` does not declare it
 --> main.sr:6:5
  |
6 |     eq(self, other: Point) : bool => self.x == other.x
  |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: write `+Point: Eq` so `+`, `==`, `"{…}"`, and the other witnesses call this method
```

Corrected:

```super
+Point: Eq = {
    x: i64
    y: i64

    eq(self, other: Point) : bool => self.x == other.x
}

+main() { print(Point{x: 1, y: 2} == Point{x: 1, y: 3}) }   // true
```

### E0205 — Which function?

Two functions may share a name when their parameter types differ. The types of the arguments then choose one. Here the type of `animal` is not known.

```super
// super check: error[E0205]: ambiguous call to `sound`
+Dog = { name: str }
+Cat = { name: str }

+sound(d: Dog) : str => "{d.name}: woof"
+sound(c: Cat) : str => "{c.name}: meow"

+hear(animal) => sound(animal)

+main() { print(hear(Dog{name: "Rex"})) }
```

```text
error[E0205]: ambiguous call to `sound`
 --> main.sr:8:18
  |
8 | +hear(animal) => sound(animal)
  |                  ^^^^^^^^^^^^^
  = help: the type of an argument is not known: declare it. Candidates: `sound(d: Dog)`, `sound(c: Cat)`
```

Corrected:

```super
+Dog = { name: str }
+Cat = { name: str }

+sound(d: Dog) : str => "{d.name}: woof"
+sound(c: Cat) : str => "{c.name}: meow"

+hear(animal: Dog) => sound(animal)

+main() { print(hear(Dog{name: "Rex"})) }   // Rex: woof
```

### E0206 — The same name twice

Other parameter names do not make another function; other types or another number of parameters do.

```super
// super check: error[E0206]: duplicate overload `area` with identical parameter types
+area(w: i64, h: i64) : i64 => w * h
+area(w: i64, h: i64) : i64 => h * w

+main() { print(area(2, 3)) }
```

```text
error[E0206]: duplicate overload `area` with identical parameter types
 --> main.sr:3:2
  |
3 | +area(w: i64, h: i64) : i64 => h * w
  |  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: change a parameter type, arity, trait bound, or `@` mutability
```

```text
```

Remove one of the two, or give it another name. The compiler also reports the place of the first one.

Everything else may have a name only once in its place: types and values of a file, the fields of a type, the variants of a sum, the parameters of a function, the entries of a literal.

```super
// super check: error[E0206]: this value has the field `port` twice
+main() { print({port: 80, host: "a", port: 81}) }
```

```text
error[E0206]: this value has the field `port` twice
 --> main.sr:2:45
  |
2 | +main() { print({port: 80, host: "a", port: 81}) }
  |                                             ^^
  = help: remove one, or rename it
```

### E0301 — Missing `@`

`bump` takes `@self`, so it changes the counter, and the call has to say so.

```super
// super check: error[E0301]: cannot mutate without `@`
+Counter = {
    n: i64 = 0

    bump(@self) { self.n += 1 }
}

+main() {
    c = Counter{}
    c.bump()
    print(c.n)
}
```

```text
error[E0301]: cannot mutate without `@`
  --> main.sr:10:5
   |
10 |     c.bump()
   |     ^
   = help: prefix the in-place argument with `@`, e.g. `@u.discount(...)`
```

The same code stands at an assignment to something that keeps no value: `none = 5`, `f() = 3`. Only a variable, a field or an element can get a new value. It also stands at an `@` that promises too much: `@acct.show()` where `show` takes plain `self` works on a copy, so nothing before the dot can change.

Corrected:

```super
+Counter = {
    n: i64 = 0

    bump(@self) { self.n += 1 }
}

+main() {
    c = Counter{}
    @c.bump()
    print(c.n)   // 1
}
```

### E0302 — Tasks and shared data

Two tasks may not change one variable:

```super
// super check: error[E0302]: cannot capture `@xs` mutably in multiple spawned tasks in the same scope
+bump(@xs, i: i64) { xs[i] += 1 }

+main() {
    xs = [1, 2, 3]
    scope {
        spawn bump(@xs, 0)
        spawn bump(@xs, 1)
    }
    print(xs)
}
```

```text
error[E0302]: cannot capture `@xs` mutably in multiple spawned tasks in the same scope
 --> main.sr:8:9
  |
8 |         spawn bump(@xs, 1)
  |         ^^^^^^^^^^^^^^^^^^
  = help: wrap `@xs` with `shared(...)` for cross-task mutation, or pass it immutably
```

Corrected, with a result from each task instead of a change:

```super
+more(x: i64) : i64 => x + 1

+main() {
    xs = [1, 2, 3]
    scope {
        a = spawn more(xs[0])
        b = spawn more(xs[1])
        xs[0], xs[1] = await a, await b
    }
    print(xs)   // [2, 3, 3]
}
```

For a value that many tasks change, use a `shared` cell or a channel (chapter 14).

A task also has its own copy of every `state` of the module. What it stores there is lost when it ends, so the compiler refuses it, also when the change is in a function that the task calls:

```super
// super check: error[E0302]: `finish` changes the state `done`, but this task works on a copy of it
state done: i64 = 0

finish() { done += 1 }

+main() {
    await spawn finish()
    print(done)
}
```

```text
error[E0302]: `finish` changes the state `done`, but this task works on a copy of it
 --> main.sr:7:17
  |
7 |     await spawn finish()
  |                 ^^^^^^^^
  = help: send the value through a channel, return it from the task, or use a `shared` cell
```

Corrected with a `shared` cell, which all tasks reach:

```super
done = shared 0

finish() { @done += 1 }

+main() {
    await spawn finish()
    print(done.load())   // 1
}
```

### E0303 and E0304 — Unused variables and parameters

While you work these are warnings: `super check` and an ordinary `super build` print them and go on, and `super run` does not mention them. `super build --release` treats them as errors. So does every command when the environment variable `SUPER_DENY_UNUSED=1` is set.

```super
// super check warns: warning[E0303]: unused variable 'retries'
// super check warns: warning[E0304]: unused parameter 'factor'
+scaled(value: i64, factor: i64) : i64 => value * 2

+main() {
    retries = 5
    print(scaled(4, 3))
}
```

```text
warning[E0303]: unused variable 'retries'
 --> main.sr:6:5
  |
6 |     retries = 5
  |     ^^^^^^^^^^^
  = help: prefix it with an underscore: `_retries`
```

```text
warning[E0304]: unused parameter 'factor'
 --> main.sr:3:21
  |
3 | +scaled(value: i64, factor: i64) : i64 => value * 2
  |                     ^^^^^^^^^^^
  = help: prefix it with an underscore: `_factor`
```

Use the name, remove it, or start it with an underscore if it has to stay:

```super
+scaled(value: i64, _factor: i64) : i64 => value * 2

+main() {
    print(scaled(4, 3))   // 8
}
```

### E0305 — Unused import

A `use` whose names appear nowhere in the file. This is a warning in every kind of build, because the import changes nothing; `SUPER_DENY_UNUSED=1` makes it an error. Remove the line, or the name between the braces. In a law file, the program that it belongs to is there without a `use`; writing one gives this warning too.

### E0306 — A change that is lost

A function value and a task get a copy of each variable that they use from outside (chapter 11). Changing the copy has no effect on the original, so the compiler refuses it.

```super
// super check: error[E0306]: this changes a copy of `total`, and the change is lost
+main() {
    total = 0
    add = |n| { total += n }
    add(5)
    print(total)
}
```

```text
error[E0306]: this changes a copy of `total`, and the change is lost
 --> main.sr:4:17
  |
4 |     add = |n| { total += n }
  |                 ^^^^^
  = help: function values and tasks capture copies; return the new value, loop with `for`, or keep `total` in a `shared` cell
```

Corrected:

```super
+main() {
    total = 0
    add = |sum, n| => sum + n
    total = add(total, 5)
    print(total)   // 5
}
```

The other change that would be lost is one of the list that a `for @` loop goes over. At its end the loop puts the elements back that it started with:

```super
// super check: error[E0306]: this changes `xs`, and the end of the `for @` loop over it undoes that
+main() {
    xs = [1, 2, 3]
    for @xs {
        it += 10
        if it == 12 { @xs.push(4) }
    }
    print(xs)
}
```

```text
error[E0306]: this changes `xs`, and the end of the `for @` loop over it undoes that
 --> main.sr:6:24
  |
6 |         if it == 12 { @xs.push(4) }
  |                        ^^
  = help: change `xs` after the loop, or go over its positions: `for i in 0..xs.len()`
```

Corrected:

```super
+main() {
    xs = [1, 2, 3]
    for @xs { it += 10 }
    if xs.contains(12) { @xs.push(4) }
    print(xs)   // [11, 12, 13, 4]
}
```

### E0307 — An ignored error

A call that may fail stands on a line of its own. If it fails, nobody learns of it. This is a warning; the program still runs.

```super
// super check warns: warning[E0307]: the error of this call is ignored
save(n: i64) : i64! {
    if n > 1 { fail "disk full" }
    n
}

+main() {
    save(2)
    print("saved")
}
```

```text
warning[E0307]: the error of this call is ignored
 --> main.sr:8:5
  |
8 |     save(2)
  |     ^^^^^^^
  = help: handle it with `or err { … }`, or write `_ = …` to ignore it on purpose
```

Corrected:

```super
save(n: i64) : i64! {
    if n > 1 { fail "disk full" }
    n
}

+main() {
    save(2) or err {
        print("not saved: {err}")
        return
    }
    print("saved")
}
```

An error that `main` itself fails with, as in `+main() { fail "gone" }`, stops the program: `error: gone` goes to standard error and the exit status is 1.

### E0308 — A list that is converted for a call

A `[u8]` keeps each number in one byte. The parameter `@out` below has no type, so the function may store any number in it. The list is therefore copied into one with room for that, and copied back and checked after the call. For a long list and a short function that is most of the work. This is a warning; the program still runs.

```super
// super check warns: warning[E0308]: this `[u8]` is converted before and after the call
put(@out, at: i64, byte: i64) { out[at] = byte }

+main() {
    out: [u8] = [0; 1000]
    put(@out, 0, 65)
    print(out[0])
}
```

```text
warning[E0308]: this `[u8]` is converted before and after the call
 --> main.sr:6:9
  |
6 |     put(@out, 0, 65)
  |         ^^^^
  = help: `out` has no type, so it may take any number: declare `@out: [u8]`
```

Corrected:

```super
put(@out: [u8], at: i64, byte: i64) { out[at] = byte }

+main() {
    out: [u8] = [0; 1000]
    put(@out, 0, 65)
    print(out[0])
}
```

### E0309 — `or` where nothing is missing

`or` gives the value on its right when the one on its left is `none` or an error. A `bool` or an `i64` is neither, so the right side would never be used. Most often two conditions were meant, which `||` joins.

```super
// super check: error[E0309]
is_weekend(day: i64) : bool => day == 6 or day == 7

+main() { print(is_weekend(7)) }
```

```text
error[E0309]: this `bool` is never missing, so what follows `or` is never used
 --> main.sr:1:32
  |
1 | is_weekend(day: i64) : bool => day == 6 or day == 7
  |                                ^^^^^^^^
  = help: `||` is true if one of two conditions is
```

Corrected:

```super
is_weekend(day: i64) : bool => day == 6 || day == 7

+main() { print(is_weekend(7)) }
```

### E0401 — The place of a `state`

`@` gives access for one call. A function cannot return that access.

```super
// super check: error[E0401]: the place `@tally` cannot be returned or stored
state tally = [0]

+all() : _ {
    return @tally
}

+main() { print(all()) }
```

```text
error[E0401]: the place `@tally` cannot be returned or stored
 --> main.sr:5:5
  |
5 |     return @tally
  |     ^^^^^^^^^^^^^
  = help: use its value: `tally` without the `@`
```

Return the value:

```super
state tally = [0]

+all() : _ => tally

+main() { print(all()) }   // [0]
```

### E0501 — A compile-time check failed

```super
// super check: error[E0501]: `Pair` has 16 bytes, not 8
#assert_size(Pair, 8)
+Pair = {
    a: i64
    b: i64
}

+main() { print(Pair{a: 1, b: 2}.a) }
```

```text
error[E0501]: `Pair` has 16 bytes, not 8
 --> main.sr:2:1
  |
2 | #assert_size(Pair, 8)
  | ^^^^^^^^^^^^^^^^^^^^^
```

Two `i64` take 16 bytes, so `#assert_size(Pair, 16)` passes. Mistakes in compile-time functions, and a `#simd` loop that ends early, have this code too.

### E0502 — A law is broken

`super verify` prints the inputs that break the law.

```super
// super verify: error[E0502]: law `half_twice` falsified
#law("halving and doubling gives the number back")
half_twice(n: i64) {
    #assert((n / 2) * 2 == n)
}
```

```text
error[E0502]: law `half_twice` falsified (E0502); counterexample: n=1; assertion failed: 4:5; #assert((n / 2) * 2 == n); (n / 2) * 2 == n = false
 --> half.law.sr:3:1
  |
3 | half_twice(n: i64) {
  | ^^^^^^^^^^^^^^^^^^^^
```

The law forgets odd numbers. Either the code is wrong or the law is; here it is the law:

```super
#law("halving and doubling an even number gives it back")
half_twice(n: i64) {
    ensure n % 2 == 0 else { return }
    #assert((n / 2) * 2 == n)
}
```

### E0503 — A law that says nothing

The law could not be decided, never reached an assertion, or has a condition that no input meets. A `#proof` that does not hold, or that names an unknown law, has this code too, and so has a law that changed under `--locked-laws`.

```super
// super verify: error[E0503]: law `has_length` was never exercised
#law("a text has a length")
has_length(s: str) {
    ensure len(s) < 0 else { return }
    #assert(len(s) >= 0)
}
```

```text
error[E0503]: law `has_length` was never exercised (E0503): none of 8192 samples met its preconditions and reached an assertion; not proved because it depends on `s` (str), which has no bitvector encoding
 --> never.law.sr:3:1
  |
3 | has_length(s: str) {
  | ^^^^^^^^^^^^^^^^^^^^
```

### E0601 — More than it may use

```super
// super check: error[E0601]: `stamp` uses `clock`, but declares `#uses()`
use std.sys.time.{wall_clock_ns}

#uses()
+stamp(name: str) : str => "{name}-{wall_clock_ns()}"
```

The message shows the calls that lead to the clock. Pass the time in as an argument, or write `#uses(clock)`. For a dependency, `uses = ["clock"]` in its entry in `Pod.toml` allows it.

### E0504 and E0505 — Rules for benchmarks

These two exist to keep the benchmarks of Super honest: a benchmark has to be written in Super, not in calls to the runtime. You meet them only when you work on Super itself. Your own projects may have a directory named `benchmarks` with anything in it.

E0504 says that a program of the benchmark suite uses `host`. `super check` and `super verify` report it.

E0505 says that the runtime of Super contains a function made for one benchmark. `super verify` looks for that only inside the repository of Super.

### T001 to T004 — Templates

`compile_html` and `compile_text` of `std.html.template` check a template while the program is compiled:

| Code | Meaning |
|---|---|
| T001 | Syntax: a tag that is not closed, an unknown filter |
| T002 | A name or a partial that is not in the list you gave |
| T003 | A value that cannot be turned into text |
| T004 | A value in a place where escaping for HTML is not enough: inside `<script>`, `<style>`, `onclick="…"` or `style="…"`, in an attribute without quotes, among the attributes of a tag, or as the start of an address such as `href="{{x}}://…"`. Some of these are only found when the template is filled in, as an error of `render` |

```super
// super check: error[T004]: T004: interpolation in <script> requires js(x) or raw(x)
use std.html.template.{compile_html}

+main() {
    page = compile_html("<script>{{user}}</script>")
    print(page)
}
```

```text
error[T004]: T004: interpolation in <script> requires js(x) or raw(x)
 --> main.sr:5:12
  |
5 |     page = compile_html("<script>{{user}}</script>")
  |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: use js(x)/css(x) for script/style, quote attributes, or raw(x) (greppable escape hatch)
```

---

## Appendix C — The Production Checklist

Go through this list before the first real users arrive, and again before a large release. Where the book shows how to do a thing, the item says where.

### C.1 Build

- [ ] `super fmt --check .` and `super check` pass on the build server.
- [ ] `super test .` and `super test --native .` pass.
- [ ] `Pod.lock` is in the repository of the program.
- [ ] The release is built for the machine it will run on: `--target` for the system, `--target-cpu` for the processor. The default of `release` is the processor of the build machine.
- [ ] The versions of Super and of the C compiler are written down with each release.
- [ ] The VM and the native program print the same for the same input (Appendix A.4).

### C.2 Tests

- [ ] Functions that only compute are tested with exact values.
- [ ] Every parser is tested with broken input too, not only with input that it accepts.
- [ ] Code that depends on time takes the time as a parameter, so that no test has to sleep.
- [ ] Every route of a web server has a test that calls it (chapter 18, chapter 34).
- [ ] Rules that must hold for all inputs are written as laws, and `super verify` passes.

### C.3 Limits

- [ ] There is an upper limit for the size of a request, a message, a line and a file. `ServeConfig` has the limits of the web server (chapter 18).
- [ ] Every channel has a size, and you decided what happens when it is full: wait, drop, or refuse (chapter 14).
- [ ] Every cache has a size and a rule for what goes first (example 16).
- [ ] No map or array in a `state` grows forever. Its memory is in use until you remove the entries.

### C.4 Interfaces

- [ ] Every error answer of an API has the same JSON form and a fitting status code.
- [ ] Unknown commands and broken messages are refused and counted.
- [ ] A binary format has a written description and a version number.
- [ ] Lost connections, timeouts and half-received messages have tests.

### C.5 Tasks and state

- [ ] One task owns each piece of data that changes; the others send it messages. The alternative is a `shared` cell (chapter 14).
- [ ] A channel is closed when nothing more will come, so that a loop over it ends.
- [ ] The server stops cleanly: it takes no new requests, finishes the ones it has, and closes its files and connections.
- [ ] With more than one worker, nothing depends on `state` being common to all: workers are processes and share no memory (chapter 18).

### C.6 Security

- [ ] Passwords and keys come from the environment or a secret store, never from the source.
- [ ] Tokens expire, and a test checks it with a given time.
- [ ] Passwords are stored with a slow hash that has a salt, and secrets are compared in constant time (chapter 21).
- [ ] Values go into SQL as parameters, never as part of the text (chapter 18).
- [ ] Everything that becomes a path or a command is checked first.
- [ ] Logs contain no tokens, passwords or personal data.
- [ ] A WebSocket server checks the `Origin` header.

### C.7 Watching it run

- [ ] Log lines have a level and something that connects the lines of one request.
- [ ] There are counters for requests, errors, refused messages and the length of queues.
- [ ] Times are kept as a histogram, so that you see the slowest requests and not only the average (chapter 41).
- [ ] There is an address that says whether the server and its database work.

### C.8 Speed

- [ ] You measured before you changed anything, with a release build, on the machine that matters.
- [ ] Hot loops work on arrays of numbers and allocate nothing.
- [ ] `super disasm --jit` shows that the hot functions are compiled, if the program runs in the VM.
- [ ] After each optimization the tests still pass and the results are the same.
- [ ] The `fast` profile is used only if the program does not depend on exact floats (Appendix A.4).
