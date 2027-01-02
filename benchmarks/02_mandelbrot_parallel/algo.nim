# 02_mandelbrot - 1024x1024 maxiter 128, threads take every n-th row, 32 points of a row at a time
import std/[cpuinfo, math, typedthreads]

const
  W = 1024
  H = 1024
  MaxIter = 128
  Lanes = 32

type
  Job = object
    first, step, sum: int
  Reals = array[Lanes, float]
  Ints = array[Lanes, int]

# A block of points runs until the last of them has escaped; `inside` is 1 for those still counting.
proc row(y: int): int =
  let cy = (float(y) / float(H)) * 2.0 - 1.0
  var count: Ints
  for x in countup(0, W - 1, Lanes):
    var cx, zx, zy: Reals
    var inside: Ints
    for i in 0..<Lanes:
      cx[i] = (float(x + i) / float(W)) * 3.5 - 2.5
      inside[i] = 1
    for _ in 0..<MaxIter:
      var left = 0
      for i in 0..<Lanes:
        let zx2 = zx[i] * zx[i]
        let zy2 = zy[i] * zy[i]
        inside[i] = inside[i] and int(zx2 + zy2 <= 4.0)
        count[i] += inside[i]
        left = left or inside[i]
        zy[i] = 2.0 * zx[i] * zy[i] + cy
        zx[i] = zx2 - zy2 + cx[i]
      if left == 0: break
  sum(count)

proc work(job: ptr Job) {.thread.} =
  var sum = 0
  for y in countup(job.first, H - 1, job.step): sum += row(y)
  job.sum = sum

proc main() =
  # Two hardware threads share the vector units of one core.
  let workers = max(countProcessors() div 2, 1)
  var jobs = newSeq[Job](workers)
  var threads = newSeq[Thread[ptr Job]](workers - 1)
  for t in 0..<workers:
    jobs[t] = Job(first: t, step: workers)
    if t > 0: createThread(threads[t - 1], work, addr jobs[t])
  work(addr jobs[0])
  joinThreads(threads)
  var cs = 0
  for job in jobs: cs += job.sum
  echo "CHECKSUM=", cs

main()
