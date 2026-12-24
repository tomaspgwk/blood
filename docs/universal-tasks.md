# Universal tasks

Status: normative for the rules. "State" says which of them the runtime keeps today.

One task type runs any work. The program says which work is independent (`fork`, `all`, `par_map`) and which
external limits apply (`max_concurrency`, a bounded `Channel`). The runtime decides where and when a task runs.

## Rules

1. A program never declares that a task computes, waits or blocks. No API asks for it.
2. A task that waits holds no CPU and no place in the pool.
3. A task that computes is not interrupted for the benefit of the pool. It gives up its place instead: after
   2 ms it stops counting against the width, and other work runs beside it.
4. The pool never uses more CPUs than it was given. `BLOOD_THREADS`, the CPU affinity and the CPU quota are
   hard limits, also when rule 3 suffers.
5. A task belongs to a scope, and the scope ends after all of its tasks.
6. The compiler infers what may suspend. An annotation is the last resort, for a measured cost that inference
   cannot remove.

## Consequence for memory

By rule 3, a program that only computes can run up to `2 * width()` tasks at once. Bound tasks that use much
memory with `scope(max_concurrency = N)`.

## Acceptance

Same work, same CPUs, no tuning. Blood must beat the best rival in each class. `bench/scheduler-eval` measures
all rows except the last two.

| Class | Rows | Rivals |
|---|---|---|
| CPU | `w1`, `w2`, `w8`, long jobs | Rayon, Go, Tokio (`w8`) |
| Waiting | `w3`, `w4`, `w5`, `w6`, 10,000 tasks that sleep | Tokio, Go |
| Mixed | `w7` with `N` = every CPU | Tokio, Go |

A row where the pool is narrower than the CPUs it can run on says nothing about rule 3. Confine every program
to the same CPUs (`taskset`, `run-cgroup.sh`).

## State

| Rule | State |
|---|---|
| 1, 5 | Kept |
| 2 | Kept on x86-64 Linux for each wait of a task on a pool worker, except the waits in "Limits". Broken on other targets past `Tasks.carrier_limit()`: a task that waits holds an OS thread there, so further tasks queue. |
| 3 | Kept where the pool covers its CPUs: the pool lets one more task run, and the host shares the CPUs. In a narrower pool on x86-64 Linux a computing task stands still for each task that waits for a CPU, and only for as long as one waits (`std/rt/turns.blood`). Not kept in a narrower pool on other targets, or when the program handles `SIGURG` itself. |
| 4 | Kept |
| Maps | `par_map`, `par_for`, `par_for_chunks_mut` and `par_map_dynamic` obey the same rules for each item, not only for each job: the jobs share the items (`std/rt/ranges.blood`), and when an item waits, another job continues with the rest. |
| 6 | Kept. A task can wait at any call, so nothing infers or marks what may suspend. The compiler infers which scopes need no cancel state of their own (`compiler/check/conc/lone.blood`). |

A rival still wins, or draws, in these cases (measured 2026-12-24 on a 24-CPU Ryzen AI 9 HX 370):

- `w2` on 4 and 8 CPUs: Blood takes 2 to 9 % more time than Rayon. `w1` on 4 and 8 CPUs is a draw.
- Six chains of four stages that each compute, thus as many jobs as CPUs: Blood takes 38 % more time than Go with
  500 ns per item and a channel of 1, and 15 % more with 20 us per item and a channel of 64. With four chains Blood
  is faster.
- `par_map` over 4,000,000 items of 1 ns: a draw with Rayon on an idle host, 15 to 20 % more time on a loaded one.

## Limits

These waits hold their thread. They do not hold a CPU or a place in the pool, but each uses one of
`Tasks.carrier_limit()` threads:

- a wait for a contended `Mutex`
- `wait_any` without a deadline
- a blocking system call, which includes socket and pipe IO
- each wait below a C frame, for example in a callback that C calls

An item of a `par_*` that waits for a contended `Mutex` also holds the items that its job claimed: about 1 us of
them. After one blocking call of more than 50 us, a job of the same `par_*` calls another job before its next
blocking call. Thus a `par_*` over slow requests takes the time of one request more than a `fork` for each.

In these cases each job of a `par_*` keeps a fixed run of the items, and items of one run wait one after the other:

- in the VM and with `Tasks.Deterministic`
- in a function that C calls with trap recovery (`@export`)
- with more than 4,294,967,295 items

At most 16,384 items of one `par_*` wait at a time.

## Rules for code in the runtime and the compiler

- A task can continue on a different thread after each wait. Do not keep the address or the value of a
  thread-local across a call that can wait. `rt_tls_addr` gives the correct address only at the point of the call.
- A new `std.rt` function that a task can reach, and that reaches a C call, must be in `RT_PROCESS_BOUNDARIES`
  (`compiler/query/closed_bundle.blood`). If it is not, programs that use only `Tasks.Deterministic` stop running
  in the VM and ask for the `.Scheduler` capability. The list is part of the compiler, so build a new compiler
  before you run the tests.
- `std.rt` calls functions that only the compiler of this tree emits (`__blood_stack_switch`). The pinned seed
  compiler (`.github/release/seed.json`) cannot build this tree.
- Code that reads or moves the bottom of a deque must close the lane of its thread first (`lane_shut`).
- The jobs of a `par_*` call their code by address. The compiler does not see that this code runs on other threads.
  The fork in the VM path (`par_map_fibers` and its siblings) makes it check the captures. Do not remove that path.
- The turn signal can stop a thread at any instruction, also when it holds a lock, for up to `TURN_MAX_NS`. Its
  handler must not take a lock and must not allocate memory.
- The compiler orders the fields of a struct as it likes. When the runtime writes a field by address, get the
  address from the struct, not from a constant offset.

## Measurement

Performance cores and efficiency cores of one CPU differ by a factor of two. Run the programs that you compare in
turn, on an idle host, and compare medians.
