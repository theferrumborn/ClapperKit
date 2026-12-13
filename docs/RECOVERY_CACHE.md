# Explicit recovery cache preservation

`rve start-job REQUEST --root ROOT` starts and waits for a local Engine job from
a JSON `RenderVideo` request. Its durable job ID appears on stderr before the
wait, so an interrupted process can be resumed. `start-job` rejects a
`resume_job_id`; use `resume-job` for an interrupted, cancelled or failed job.
These local CLI job commands read current Scene1–20 files through the engine's
version-aware byte parser. Scene20 decimals use the exact parser and Scene1–19
keep their legacy decoding policy. The separate frozen agent/MCP dispatch
remains limited to its existing Scene1–18 contract.

`rve resume-job` opens an existing Engine registry, resumes one interrupted,
cancelled or failed job, and waits for a terminal result. It accepts a complete
JSON `RenderVideo` request with `resume_job_id`, original scene/output/audio paths,
backend and encoder settings. The engine verifies the checkpoint, source identity,
build identity and settings exactly as for ordinary resume. Supplying the complete
request avoids inferring missing fields from historical records. The CLI requires
explicit `backend` plus all six `options` fields: `speed`, `quantizer`, `threads`,
`fragment_frames`, `frame_cache`, and `pipeline`. Audio paths must match the prior
job when present.

Foreground `start-job` and `resume-job` install a cooperative signal handler
before input admission for ordinary and RF64 inputs. Ctrl-C requests cancellation;
after a job ID exists, the command forwards it to the job owner and waits for a
terminal result and ordinary staging cleanup. It exits nonzero for a cancelled
job. Cancellation is checked between bounded operations, so an active native
call or blocking filesystem operation may delay it. A job which finishes before
the cancellation reaches it can still complete successfully. A signal before
handler installation, forced process termination and power loss remain
interruption/recovery cases. In particular, Engine opening precedes handler
installation, so a signal during registry opening is outside cooperative cleanup.
The new ordinary-input SIGINT regression coordinates cached start/resume using
the existing cache writer lock and checks removal of the child's authenticated
bundle stages. Readiness establishes a captured source and live stage; it does
not prove the worker has reached the blocked cache write, so cancellation while
inside a blocking filesystem call is outside this test's evidence. It is pending
execution; uncached cancellation uses the same
handler in source but remains a separate runtime verification gap. Do not infer
a tested platform guarantee.

In a process-scoped renderer build, the regression checks ordinary start
cancellation and the expected cross-process resume refusal, and explicitly
reports `SKIP resume-SIGINT runtime`. Such a pass is not resume-cancellation
acceptance. A workspace-scoped dependency identity is required to execute the
test's resumed SIGINT/cleanup half; the production identity gate stays intact.

A separate Unix uncached regression is prepared in source and remains unrun.
It observes the test-owned child as stopped with `ps`, rechecks the durable
running/source checkpoint, sends pending SIGINT and resumes that same child.
It requires actual terminal cancellation and removal of the captured owned
stages; completion races allow at most three fresh fixtures and never count as
cancellation evidence. Each possible video output is 30 seconds. Unsupported
process-state observation fails explicitly. Process-scoped builds still skip
the resumed-SIGINT half after proving safe resume refusal. This test adds no
production pause hook and does not establish a bound on cancellation latency.
The Unix test requires `/bin/ps -p PID -o stat=` to report stopped state `T`
and `/bin/kill` to support STOP, INT and CONT. Missing or unsupported utilities
fail explicitly rather than passing without signal evidence. Each utility runs
as a test-owned subprocess with a ten-second deadline, kill/wait cleanup and
at most 4096 captured output bytes; render-child deadlines remain separate.

For example, a silent job originally submitted with these settings can use:

```json
{
  "scene": "scene.json",
  "output": "video.mp4",
  "resume_job_id": "0123456789abcdef0123456789abcdef",
  "backend": "cpu",
  "options": {
    "speed": 10,
    "quantizer": 120,
    "threads": 2,
    "fragment_frames": 30,
    "frame_cache": true,
    "pipeline": false
  }
}
```

```sh
rve resume-job resume-request.json --root /path/to/project --preserve-recovery-cache
```

The new durable job ID is printed to stderr before waiting; a successful terminal
status is returned as JSON on stdout. On failure the command exits nonzero. If the
process is killed again, inspect that job's checkpoint and explicitly request
another resume, including this flag if desired. Already published output paths are
never overwritten. The flag is accepted only for a cached resume, and applies only
to that attempt. It does not alter stored job or MCP schemas and does not change
ordinary resume behavior.

The hint protects names of initially present cached frames until their first lookup.
Each attempted write still takes the writer lock, scans and validates the actual
directory and enforces the existing byte and entry limits. If it cannot fit without
evicting protected entries, the frame is encoded but is not cached. Other writers
may still remove entries; corrupted entries are verified and recomputed. Unrelated
or never-requested initial keys can prevent new cache writes for the entire attempt,
which can reduce reuse after a later interruption. This is an explicit workload
tradeoff, not a guarantee of more cache hits or less elapsed time.

`recovery_resume_cli` tests a silent 64×64 job through two real process losses,
settings mismatch rejection and complete re-encoding. A separate
1080p A/V comparison
used the CLI with two process losses and independently checked every frame and
WAV sample. It is one short synthetic CPU fixture and does not establish
long-duration, GPU, perceptual or playback recovery quality.
