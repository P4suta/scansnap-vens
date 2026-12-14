# Prepare and publish a release

## Prepare the version

release-plz compares the five scanner packages with their published version tag.
It updates the shared workspace version, Cargo lockfile, and changelog in a draft pull request.
Review the proposal and merge it when the required checks pass.

The proposal workflow uses the release-plz GitHub App through a read-only Doppler Service Token in the `release-proposal` environment.
Restrict the environment to the protected default branch.
Run [Verify release App access](https://github.com/P4suta/scansnap-vens/actions/workflows/verify-release-app.yml) before setting the repository variable `RELEASE_PROPOSALS_ENABLED` to `true`.
Replace the environment's `DOPPLER_TOKEN` before the Service Token expires, and run the access check again.
Revoke the old Service Token after the access check passes.

## Verify the candidate locally

Select the product version from the merged proposal and its full commit SHA.
The build accepts a commit in the history of protected `main`.
Set `version` and `source_sha` to the selected values.
Check out the commit in a clean working tree and run the [local scan checks](adr/verify-scan-integrity-locally-before-release.md) before dispatching the build.

```sh
mise x -- just verify-candidate "$source_sha"
```

The command checks that `HEAD` matches the full SHA and that the index and working tree are clean, including untracked files.
It repeats both checks after the workspace checks and at the end.
During development, `mise x -- just verify-local` runs the same sequence without the Git checks.
Routine continuous integration runs `mise x -- just check`, which includes the fast regressions with redacted scanner recordings and virtual clocks.

Use Docker with Buildx and Linux containers on Arm64 or x86-64.
The [verification image](../verification/scan/Dockerfile) pins Rust, Kani 0.68.0, Z3 5.4.1, and cargo-mutants 27.1.0.
The first build downloads the tools and locked dependencies.
After the workspace checks, the runner starts one container at a time without network access.
Each container has limits of two CPUs, 4 GiB of memory, and 900 seconds.

### What the local checks cover

The [scan rules](scan-rules.md) distinguish the recorded behavior from host policy.
The `scan-specification` package checks the rules and recordings without a dependency on the driver.
The package check replays 66,214 changes to the three redacted recordings before the proofs run.
The local checks reject an incomplete replay or a missing substitution test.
The [rule proofs](../crates/vens-core/src/job/specification/proofs.rs) require exactly one applicable rule for the feed sensors, image reads, sense data, recovery, page height, and job end.
The diagnosis proof covers the initial status request without a reservation and all ten operations during a reservation.
It checks that the host never asks for sense data about a failed sense request.
The handoff proof requires one outcome for every reservation state, status word, and retry count during the paper check and its possible diagnosis.
A handoff permits at most 202 command attempts, including a fresh retry allowance for the diagnosis.
The bridge must refuse the job even when the diagnosis succeeds.
The feeder proof varies every length and sense field to separate jams, empty feeders, cover warnings, possible overlaps, and all other outcomes.
The registration proof distinguishes exactly eight `FF` bytes from every other 64-bit identifier and carries a present value unchanged into the reservation.

The selector proof covers every pattern of matches in tables of three, four, five, and nine rules, even when two rules give the same result.
The settings proof requires a unique 32-byte pre-read payload and a unique 80-byte parameter payload under the [request rules](../crates/vens-core/src/job/specification/requests.rs).
The [command proofs](../crates/vens-core/src/job/specification/frames.rs) compare the decoder with the required byte layout for all ten operations.
They vary every byte and every length through 65 header bytes and 81 payload bytes, one byte beyond each limit.
For a given sender and operation, two accepted requests must agree in every byte, including padding.
The host checks cover discovery, keepalives, reservation, release, and the sender addresses in commands.
The job proofs compare the driver's encoded requests with the same rules that interpret the recordings.
The [driver checks](../crates/vens-core/src/job/refinement.rs) also require a decreasing bound on retries within a side.

The runner compares the [proof list](../xtask/src/verification/proof.rs) with `cargo kani list` in each of `scan-specification`, `vens-core`, `vens-net`, `vens-escl`, `vens-cli`, and `vens-daemon`.
A full run rejects a missing or unregistered proof.
Kani must reach each named boundary case and pass its loop unwinding checks.
The runner rejects conflicting results and missing or duplicate summaries.

The [job proofs](../crates/vens-core/src/job/proofs.rs) check [page wraparound](../crates/vens-core/src/scan/proofs.rs), sequence exhaustion, both 100-retry limits, side order, sheet counts, and cleanup.
The page proof derives the wire index from every possible 32-bit sheet count.
The host count saturates at its largest value while the wire index continues to wrap.
The read and sheet proofs vary the wire position independently of the reported count.
They must reach the first front, the first back, and the following front with the count still at its limit.
The command tests compare the proof inputs with two full cycles of the index for both sides and every sequence number.
The job proofs check the feed sensors, registered host, final chunk, sense data, and page height before the next side or sheet.
The [sense decoder](../crates/vens-core/src/sense/proofs.rs) and the job's response to a diagnosis after an image read use every reply length through 3,145,792 bytes.
The first 64 bytes vary independently and the remaining bytes are zero.
The decoder must reject a long reply even when its low byte or low word matches the 18-byte allocation.
If a request for error details fails, the job sends an end command only after the scanner has accepted the start command.
The end command starts with a fresh retry budget and retains any previous job error.
After a rejected image with `CHECK CONDITION`, the host can request sense data, end the job, and request sense data about the end command.
The independent cleanup proof bounds the sequence at 303 command attempts, including up to 100 retries per command.
The driver proof checks the commands, the retry counters, and the original error at each transition.
It covers every `JobError` value and its fields, including errors that can't arise in a given phase.
If storage rejects a fragment or a measured side, the driver must preserve the sheet position and start cleanup.
The [network tests](../crates/vens-net/tests/scan.rs) disconnect the scanner at each step after a failed append and check that the caller receives the storage error.
The bound assumes that each operation returns.
The identifier proof varies the reply length from zero to 3,145,792 bytes, the two prefix bytes, and the first payload byte.
It checks the start address and length of the data that the job passes to storage.
The storage proof covers the same positions and every reply that the identifier proof permits the host to store.
It checks that rejecting a fragment preserves the sheet position and any required diagnosis.
The dimension check covers the same range of reply lengths and varies the first 34 bytes.
Only 32-byte and 34-byte replies with a height from 1 to 65,535 lines can finish a page.
The [image checks](../crates/vens-core/src/jpeg/proofs.rs) cover arbitrary inputs through 27 bytes and selected longer frame layouts.
For each supported frame marker, they check every declared frame length and each input prefix through the first component.
The field readers and height correction reject frames that declare fewer than 11 bytes.
Before delivery, the page checks also verify baseline coding, the component table length, scan boundaries, and the end marker.
The grayscale proof varies the component and scan fields of a 28-byte page.
The color proof varies all three labels, selectors, and sampling factors for a single interleaved scan.
The marker checks vary the leading segment marker and test a run of fill bytes before the frame.
The restart check varies every interval and both restart numbers in a scan with two restart markers.
Another proof varies nine consecutive restart numbers to cover a complete cycle and the return to zero.
After the last scan, the end marker check covers every suffix up to ten bytes long after removing marker fill bytes.
Page correction can shorten the image but can't add lines.
The checks don't decode compressed pixels or measure the spacing between restart markers.

The network checks cover discovery, reservation replies, command headers, [receive capacity](../crates/vens-net/src/channel/proofs.rs), and [release after a job](../crates/vens-net/src/session/proofs.rs).
The [wire checks](../crates/vens-core/src/wire/proofs.rs) vary every write offset, source length through 16 bytes, and destination length through 128 bytes.
They also cover four-byte reads at every offset in packets up to 40 bytes long.
The [registration checks](../crates/vens-net/src/session/registration.rs) vary all 64 status bytes, all lengths through 64 bytes, and the full command status word.
Before reservation, the host must report all 32 bits of an unknown status without requesting sense data.
For a successful command with a short reply, the error must give both the required and received lengths.
The reservation must carry the prepared host ID for every address, port, paper state, and reservation result.
The [handoff checks](../crates/vens-net/src/session/handoff.rs) run the retry loop for every busy streak and every point of expiry through 101 attempts.
Each attempt checks the reservation before sending and each retry requires a busy pause.
The final response can have any 32-bit status.
The reservation proof varies the reservation request, confirmation, and current time across all nondecreasing 64-bit clock readings.
It proves that the live predicate fails at the 30-second boundary before the proof can consume a queued keepalive answer.
The daemon tests close the client during a busy handoff and require release before another status command.
Eleven channel proofs separate the first status, each known diagnosis status, every unknown diagnosis status, and the diagnosis-length boundaries.
They fix 0, 13, 14, 17, 18, 19, and 64 bytes at the channel boundary.
The channel proof varies every declared reply length and buffer capacity and preserves the exact returned slice length.
The decoder proof varies every length through 64 bytes and every input byte that can affect the result.
They check each outgoing header with the rules for the recordings and stop at the first busy pause.
The scanner reports a registered host and paper in the top chute.
An exhaustive typed proof preserves every condition, decoding error, and associated field from the decoder.
The [daemon proof](../crates/vens-daemon/src/job/proofs.rs) varies every byte of a diagnosis through 64 bytes.
It compares the reason for refusing the job, the bridge's response and HTTP status, and the fault on an already failed scan with the independent feeder rules.
Another daemon proof preserves all 32 command-status bits and distinguishes exact `BUSY`, missing registration, and unreachable scanners through the HTTP response.
The recovery rules determine when a diagnosis ends a scan.

The session proof uses January 1, 2026.
The job proof compares every supported timestamp with the [host profile](../crates/vens-core/src/job/specification/station.rs).
The [request check](../crates/vens-core/src/command/proofs.rs) compares all 64 header bytes for 6-byte, 10-byte, and 12-byte commands.
For each sheet and side, the page check follows the image and dimension requests through encoding.
It checks the page identifier, side, sequence number, and transfer sizes in the transmitted bytes.
The release proof starts with a scan result and uses a scripted stream.
It checks that a release failure preserves the original sheet count or scan error.
Other proofs check button events, the last 16 press identifiers, keepalive retries, and the 30-second reservation deadline.
The check also verifies that a late reply can't renew an expired reservation.
The [keepalive checks](../crates/vens-core/src/keepalive/proofs.rs) cover the first send and a second poll after an answer for any nondecreasing pair of 64-bit timestamps.
Kani uses [Z3](https://github.com/Z3Prover/z3/releases/tag/z3-5.4.1) to check that the round number equals the elapsed milliseconds divided by 15,000 and rounded down.
The proof includes the boundaries at 60 and 75 seconds and a gap of `u64::MAX` milliseconds.
A separate check varies both round numbers to verify the retry interval, the three attempts per round, and the reset after a round change.

The [transfer proofs](../crates/vens-escl/src/bridge/transfer/proofs.rs) compare the behavior of a bridge with two queue slots to an independent model.
The first two checks cover up to six operations after reservation.
A separate induction step starts in any matching scanning state and checks that one permitted operation preserves agreement.
The operations include a new page, a request for the next page, a successful write, and a failed write that returns the page for retry.
The checks account for each pending, delivered, or dropped page.
Once the queue loses a page, no later page can reach a reader.
An exhaustive test also compares 387,854 paths through 12 operations for simplex and duplex jobs.

The [queue proof](../crates/vens-escl/src/bridge/proofs.rs) checks one insertion or removal at production capacity with an arbitrary head, length, and slot.
The feeder proof varies the time of the refusal, the write, and the status request across all nondecreasing 64-bit clock readings.
The ten-second display interval starts when the write succeeds, provided no other job has started.
The [lifecycle checks](../crates/vens-escl/src/bridge/transfer/lifecycle.rs) cover cancellation, delayed writes, faults, and the 10-second and 60-second deadlines.
They check that a second job can't displace a pending page.
Two checks drain a full queue, one with a third page that the queue can't hold and one without that extra page.
Each check covers normal completion and all five faults.
When two readers wait, only the second can receive a page or the end of the job.
The [response proof](../crates/vens-daemon/src/http/proofs.rs) checks that HTTP 200 preserves the page address, length, and `image/jpeg` type.
It covers every length through the combined payload limit of 256 read replies.
It distinguishes HTTP 404 at the end of a job, HTTP 409 for each of five failures, and HTTP 503 for a displaced reader.
The proof ends at the response body.
The [server tests](../crates/vens-daemon/tests/server.rs) exercise the socket connection.
Other checks cover job identifiers and requests for a different job.
The [settings proof](../crates/vens-escl/src/settings/proofs.rs) combines omitted, supported, and representative unsupported settings.
It checks the selected sides or the first error in the order of input source, color mode, document format, resolution, and duplex mode.
These checks complement the [emulator and hardware runs](adr/verify-with-an-emulator-and-explicit-hardware-runs.md).

The [recovery check](../crates/vens-cli/src/report/proofs.rs) compares the number of saved images with the sheet count after a release or trace write failure.
It checks the sheet number to reload or resume from for every positive file count.
After a possible double feed, the command asks the user to compare the images with the originals before choosing a sheet.
The [button capture check](../crates/vens-daemon/src/capture/proofs.rs) compares the page count and total image size to the limits of 256 sides and 256 MiB.
For all 256 pages, the PDF check verifies that the page, image, and content stream use distinct references.
It checks for conflicts with earlier pages, the catalog, and the page tree.
The emulator checks that a stack of 128 duplex sheets produces one document and a larger stack leaves none.

Finally, [cargo-mutants](../xtask/src/verification/mutations.rs) changes the discovery, scan, storage, command, and transfer paths in groups of up to 20 mutations.
Each group runs tests from the scanner libraries, both commands, and the emulator.
Missing targets, surviving mutations, timeouts, and incomplete results fail local verification.
Mutations that fail to compile count as unviable.
Each target needs at least one caught mutation.

To investigate a failure, run `mise x -- just prove` or `mise x -- just mutants` for the full stage.
Pass a proof name or package to `prove` and a source file to `mutants` to narrow the run.
A filename such as `job.rs` selects every matching target.
Use a repository path to select one file.

```sh
mise x -- just prove scan-specification
mise x -- just prove image_identifiers
mise x -- just mutants bridge.rs
mise x -- just mutants crates/vens-net/src/scan.rs
```

After an interruption, rerun the full candidate command.
The runner validates each log in `target/scan-verification` for the current image digest.
It keeps a process-scoped tag on that image until the verification command finishes.
Changes to the source, tests, tools, or settings in the image change its digest.
The runner repeats missing or incomplete checks and reuses matching results.

## Build the candidate

After local verification passes, use the same commit and version for the hosted build.
Dispatch [Build release candidate](https://github.com/P4suta/scansnap-vens/actions/workflows/build-release-candidate.yml) on `main` with both values.

```sh
gh workflow run build-release-candidate.yml --ref main \
  -f source_sha="$source_sha" -f version="$version"
```

The job checks the locked version and exercises both commands from each archive.
Download the platform artifacts from the same successful run within seven days.
The Windows job runs for sources that include the Windows responder.
It links the Visual C++ runtime statically and checks the extracted x64 executables for Redistributable dependencies.
It extracts the ZIP and exercises discovery and the capabilities request with the archived daemon.
The workflow attests the Windows `*.authenticode-sha256` file with the unsigned ZIP.
The file identifies the source, the unsigned ZIP's checksum, and each executable's Authenticode digest.
The Linux artifact includes the source archive and a CycloneDX inventory.
The build compares the inventory with every tracked Cargo lockfile.
Check each downloaded set with its `SHA256SUMS` file.
Verify each file's [build provenance](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations) for the workflow on `main`.
Compare the selected commit with `SOURCE_COMMIT` inside each binary archive.
Read the source archive's commit from the unpacked tar stream with `git get-tar-commit-id`.

```sh
gh attestation verify "$asset" --repo P4suta/scansnap-vens \
  --signer-workflow P4suta/scansnap-vens/.github/workflows/build-release-candidate.yml \
  --source-ref refs/heads/main
```

## Publish the verified files

Before distributing the macOS archive, sign both executables with Developer ID Application and hardened runtime.
[Submit the signed ZIP to Apple for notarization](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow).
After acceptance, check both signatures and execute the commands from the signed distribution on Apple silicon.
Use the final signed ZIP when calculating its release checksum.

For Windows, sign `vens.exe` and `vensd.exe` with [SSL.com eSigner](https://www.ssl.com/guide/esigner-codesigntool-command-guide/) and a timestamp.
Rebuild the ZIP with the signed commands, the license files, and `SOURCE_COMMIT`.
Unpack the rebuilt Windows ZIP.
Compare the license files with the unsigned candidate.
Use [SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool) to confirm the intended signer and a timestamp for each command.
Compare the [Authenticode digests](https://learn.microsoft.com/en-us/windows/security/application-security/application-control/app-control-for-business/applocker/understanding-the-file-hash-rule-condition-in-applocker) with the attested record to verify the executable content after signing.

In Windows PowerShell, set `$candidateZip` and `$record` to the two attested candidate files.
Set `$sourceSha` to the selected commit and `$signedDir` to the unpacked archive directory.

```powershell
$archiveHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $candidateZip).Hash.ToLowerInvariant()
$expected = @("SOURCE_COMMIT $sourceSha", "UNSIGNED_ZIP_SHA256 $archiveHash")
if ((Get-Content -LiteralPath "$signedDir/SOURCE_COMMIT") -cne $sourceSha) { throw 'Source commit mismatch.' }
foreach ($command in 'vens.exe', 'vensd.exe') {
    $executable = (Resolve-Path -LiteralPath "$signedDir/$command").Path
    signtool verify /all /pa /tw /v $executable
    if ($LASTEXITCODE -ne 0) { throw "Signature verification failed for $command." }
    $digest = (Get-AppLockerFileInformation -Path $executable).Hash
    if ($digest.HashType -ne 'SHA256' -or $digest.HashDataString -notmatch '^0x[0-9a-fA-F]{64}$') { throw "Invalid Authenticode digest for $command." }
    $expected += "$($digest.HashDataString.Substring(2).ToLowerInvariant())  $command"
}
if (((Get-Content -LiteralPath $record) -join "`n") -cne ($expected -join "`n")) { throw 'The signed executable content differs from the candidate.' }
```

Exercise the signed commands from the extracted ZIP and record the checksum of the rebuilt ZIP.
Attach the attested `*.authenticode-sha256` file unchanged with the signed ZIP.

Confirm that the [release immutability endpoint](https://docs.github.com/en/rest/repos/repos#check-if-immutable-releases-are-enabled-for-a-repository) reports `"enabled": true`.
When the candidate is ready for publication, make a signed `vX.Y.Z` tag at the selected commit and verify its signature.
Push the selected tag to GitHub.
Create a GitHub release draft for the existing tag and attach the complete source archive, binaries, dependency inventory, and final `SHA256SUMS`.
Confirm the draft asset hashes match the verified files before publishing.
Download the public files and verify their hashes and the release attestation.
Use [`gh release verify-asset`](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity) to confirm the downloaded ZIP matches the immutable release asset.

If publication stops before the release goes live, resume the same draft with the original verified files.
For a correction after publication, prepare a new version.
