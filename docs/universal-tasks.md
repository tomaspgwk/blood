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
| 2 | Broken past `Tasks.carrier_limit()`: a task that waits holds an OS thread, so further tasks queue. Needs continuations (`std/rt/cont.blood`, `compiler/llvm/cont_split.blood`) behind `fork`. |
| 3 | Kept where the pool covers its CPUs (`pool_hog_scan`). Its cost to a program that only computes is not settled: measure on an idle host. Not kept in a narrower pool, which includes a container with a CPU quota: that needs a task to give its thread back while it computes. |
| 4 | Kept |
| 6 | The analysis exists (`compiler/bir/suspends.blood`). Nothing uses it by default. |
