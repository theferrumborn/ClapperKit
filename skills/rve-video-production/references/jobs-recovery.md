# Durable jobs, status and recovery

Use this workflow when a render needs a durable job ID or may need to recover
after interruption. Follow the user's storage constraints for project files,
requests, logs and outputs; prefer relative paths.

Before starting or resuming, validate the scene and calculate its exact output
duration as `duration_frames × fps.denominator / fps.numerator`. Every
initiated video must be at most 300 seconds unless the user explicitly
authorizes more. Inspect representative previews before an expensive export.

## Start a foreground job

Write `artifacts/my-video/start-request.json` with paths relative to the
`--root` project directory. This example is silent; select encoder settings
for the actual task rather than treating these values as a quality preset:

```json
{
  "scene": "scene.json",
  "output": "job-video.mp4",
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

From the repository root:

```sh
rve start-job artifacts/my-video/start-request.json --root artifacts/my-video > artifacts/my-video/job-result.json 2> artifacts/my-video/job-stderr.log
```

The command waits for a terminal result. Its stderr records `started job`
followed by the job ID; retain that ID and the exact request, binary/build identity, source
scene and assets. A successful stdout response is the terminal job status;
require `state: "completed"`, then independently verify the actual video and
any separate WAV. A queued or running status is not export success.

One process owns a project's job registry at a time. Do not run another
`start-job`, `resume-job` or `agent` process against that root to monitor a live
foreground job. The durable `.rve` registry and frame cache belong to the
engine; do not edit their records, remove locks, or invent a completed status.

For audio, include `audio_output` and `sync_manifest` paths in the original
request, for example `"audio_output": "job-audio.wav"` and
`"sync_manifest": "job-sync.json"`. The video and WAV use a shared authored
timeline and the manifest describes their alignment. They are separate files,
not audio muxed into the MP4, and synchronized playback is not automatic;
follow [audio verification](audio-captions.md).

## Resume after interruption

Wait for the previous owning process to exit. Preserve its latest durable job
ID. Copy the complete original request into `resume-request.json`, adding
`"resume_job_id": "ACTUAL_JOB_ID"`; replace the placeholder with the captured
ID. Keep the scene, output/audio paths, backend and all six options unchanged.
`resume-job` requires every option explicitly, including `frame_cache` and
`pipeline`; it rejects changed source/build identities or incompatible settings.

```sh
rve resume-job artifacts/my-video/resume-request.json --root artifacts/my-video --preserve-recovery-cache > artifacts/my-video/resume-result.json 2> artifacts/my-video/resume-stderr.log
```

`--preserve-recovery-cache` is optional and requires frame caching. It protects
initial cached entries until their first lookup; stale entries can prevent new
cache writes, so it does not guarantee a speedup. Leave `--cache-batch-size` at
its default unless its write/recovery tradeoff is needed; values above one
require preservation and pending batches may be lost on interruption.

If the original attempt used `--tiles`, repeat the same value. If it admitted
RF64 input with `--rf64-input-max-bytes`, supply an explicit sufficient budget
again on every resume; see [RF64 input](../../../docs/RF64_CLI_INPUT.md). The
latest resumed ID follows `resumed job` on stderr. After another
interruption, use that latest ID for the next attempt.

Published output files are never overwritten. If an output already exists or
resume rejects the identity/settings, inspect the error and original evidence;
do not delete finalized files or change request fields merely to force resume.
Some builds without a verified resolved renderer dependency identity use a
process-scoped fingerprint, so the same binary may reject cross-process resume.
Use a properly built and validated workspace binary for a new job; do not
assume it can resume an incompatible earlier attempt.
When intentionally creating a different export, start a new job with fresh
output paths. Recovery may reuse validated lossless frames, but re-encodes the
whole video; it is not encoded-bitstream continuation or segment splicing.

## Interactive status and cooperative cancellation

For jobs needing polling and explicit cooperative cancellation, use the
existing persistent CLI JSON-lines adapter from the outset:

```sh
rve agent --root artifacts/my-video
```

Keep that process and its stdin open. Its frozen scene contract is narrower
than the current local `start-job`/`resume-job` contract; use only supported
scenes and operations, and do not bypass a rejected version. Send one JSON
object per line through the same session, reading each response before the
next dependent request:

```json
{"id":1,"op":"render_video","args":{"scene":"scene.json","output":"interactive-video.mp4","backend":"cpu","options":{"speed":10,"quantizer":120,"threads":2,"fragment_frames":30,"frame_cache":true,"pipeline":false}}}
```

Take the returned `result.job_id`, substitute it for `ACTUAL_JOB_ID`, and send:

```json
{"id":2,"op":"get_render_status","args":{"job_id":"ACTUAL_JOB_ID"}}
{"id":3,"op":"cancel_render","args":{"job_id":"ACTUAL_JOB_ID"}}
{"id":4,"op":"get_render_status","args":{"job_id":"ACTUAL_JOB_ID"}}
```

Send `cancel_render` only when cancellation is intended. Poll status until a
terminal state; a cancellation request alone does not prove the worker stopped
or finished cleanup. Closing stdin shuts down the job owner and requests
cancellation of unfinished work, so a one-shot pipe that immediately closes
stdin is unsuitable for a render that should continue. If the process is
forcibly stopped instead, treat it as an interruption and use the recovery
workflow. Current foreground `start-job` and `resume-job` source also forwards
Ctrl-C to cooperative cancellation for ordinary and RF64 inputs and waits for a
terminal result. Verify this behavior with the built binary; its new ordinary
cached SIGINT regression is still pending execution; uncached runtime behavior
has not been verified. Engine opening occurs before handler installation, so
signals during registry opening remain interruption cases. Blocking native/filesystem
work can delay cancellation, and a job that wins the completion race can succeed.
Do not promise cooperative cleanup for every signal or process-loss path.

When renderer provenance is process-scoped, the SIGINT regression verifies only
start cancellation and safe resume refusal, with an explicit
`SKIP resume-SIGINT runtime` diagnostic. That outcome does not verify resumed
cancellation; repeat with an attested workspace build for that remaining gate.

The [recovery contract](../../../docs/RECOVERY_CACHE.md) and
[CLI process-loss tests](../../../apps/cli/tests/recovery_resume_cli.rs) record
tested behavior and its limits. A bounded GPU audio/caption recovery check
independently checked its video timestamps and separate WAV. This skill text does not itself prove current
source execution, power-loss safety, GPU/long-form endurance or visual quality.
