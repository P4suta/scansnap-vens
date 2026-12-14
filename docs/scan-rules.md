# How the bridge decides whether to keep a scanned side

On the second sheet, the front has page ID 2 and the back has page ID 3.
If the scanner repeats 2 on the back, the bridge can keep the first three images.
It can't use the fourth reply to complete the sheet.

## What the evidence establishes

The [iX1300 protocol notes](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md) describe observations on firmware `0J00`.
Their authors distinguish hardware tests from unverified interpretations.
The [project recordings](../fixtures/emulator/traces) cover an empty chute, one duplex sheet, and three duplex sheets.
Redaction replaces identifiers and image data, so the recordings preserve the command sequence but can't establish the original image quality.

The [source policy](adr/trace-each-protocol-fact-to-a-verified-source.md) gives recorded behavior precedence over a conflicting interpretation.
The [rules](../crates/vens-core/src/job/specification.rs) also define how the host responds when the evidence doesn't establish a safe continuation.
A proof can establish the consequences of those rules.
It can't predict the behavior of unobserved firmware.

## Before a scan

[Sections 4 and 5](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L347-L470) describe the two TCP connections.
Discovery and keepalive use the User Datagram Protocol.
Their responses have distinct lengths of 144 and 12 bytes.
The bridge ignores a keepalive marker in a discovery reply when it tracks acknowledgments.
The scanner accepts two values at offset 20 in the search and keepalive packets.
The [host profile](../crates/vens-core/src/job/specification/station.rs) uses zero.

The host checks the complete 16-byte greeting, including the four trailing zeros, before issuing commands.
A reservation reply has 20 bytes and a release reply has 16.
The declared length, received length, and expected length must agree.
Both the greeting and a successful release can have identical bytes, so the connection state determines which one to expect.

[Section 2.1](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L146-L174) assigns the registered host ID to the long status reply.
[Section 7.2](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L550-L563) permits extra data.
The host needs the 48-byte body but ignores any trailing bytes that fit in its receive buffer.
A clear high bit in byte 3 selects the top chute.
Otherwise, a set high bit in byte 2 indicates the front slot, which the bridge declines to use.
The exit sensor alone can't establish that a sheet is present.

The eight bytes at status offset 32 identify the registered host.
Eight `FF` bytes mean that no ID is available.
The independent registration rule treats every other 64-bit value as a present ID and requires the complete 48-byte status body.
The bridge reports a missing registration both on first contact and on a held reservation.
The ID at discovery offset 124 identifies the last host to reserve the scanner and can differ from the registered ID.
[Section 7.3](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L565-L572) permits a status request before reservation but reports that a sense request closes the connection.
If the scanner returns `CHECK CONDITION` on the first status request, the host reports the refusal without sending another command.
On `BUSY` the bridge reports contention and leaves the next attempt to the client.
[Section 8.1](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L583-L607) requires `REQUEST SENSE` on a checked command during the scan.

When the button worker hands its reservation to an eSCL client, the bridge checks the paper path again before creating the job.
The extra status check and the decision to apply section 8.1 to it are host policy.
On `CHECK CONDITION`, the bridge requests a diagnosis while the reservation remains valid and releases the scanner without feeding a sheet.
The job refusal includes the diagnosis or the reason it failed.
If the diagnosis reports an empty feeder, the bridge refuses job creation and reports the empty feeder to the client.
Only a job that already started can finish a stack.
If the reservation expires before either request, the bridge refuses the job as busy and sends no further command on the command connection.
Each request gets up to 100 retries on `BUSY`.
The bridge checks the reservation again after each pause and reports a busy scanner if the retries run out.
If the requesting client leaves, the worker stops before another retry, releases the reservation, and reports the request as abandoned.
A successful status reply authorizes job creation only when the reservation is still live after the reply arrives.
A keepalive answer that remains queued at the 30-second deadline can't renew the expired reservation.

[Sections 5.3 and 5.4](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L421-L469) distinguish normal scanning from registration and forced release.
The host requests a 30-second reservation in mode 0, supplies the registered ID and trigger port, and uses Coordinated Universal Time with a zero offset.
It leaves the force flag clear on release.

[Sections 7.1 and 8.1 through 8.4](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L534-L699) define the command layout and the tested settings.
The top chute uses a pre-read length of `0x4350`, 300 dpi on both axes, automatic color, and an automatic window length of `0xa543`.
The front slot uses `0x4410` and two different parameter bytes.
The host preserves undocumented settings from the recordings and pads command blocks with zeros.
It sends `0x88` at parameter offset 4, whose effect on overlap detection remains unverified.
Section 7.1 leaves header bytes 12 through 15, 22 through 23, 28 through 31, and 44 through 47 unspecified.
The host sends zeros in all four ranges to match the three recordings.
Whether a scanner accepts other values remains unknown.

## While a sheet is moving

[Section 8.3](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L650-L670) assigns two page IDs per sheet.
The front uses twice the zero-based sheet number and the back uses the next number, both modulo 256.
The host counts a sheet only after both sides finish.
The count in the summary stops at the largest 32-bit unsigned value, but the page IDs continue to cycle.
A reply that carries image data must match the current page and sequence.
The host accepts sequence 255 on the final fragment but refuses to wrap the sequence on the same side.
A `BUSY` reply can carry 34 bytes, as [the stack recording](../fixtures/emulator/traces/three-duplex-sheets.trace#L30-L32) shows.
Those bytes don't represent a page or a measurement.

A `CHECK CONDITION` reply can carry the last image bytes or no image data.
The host requests sense data before deciding whether to measure the side, retry, or stop.
The [diagnosis rule in section 8.1](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L605-L607) also applies when the prefix is incomplete or identifies a different fragment.
The host discards the rejected fragment, requests sense data, and ends the job with the original prefix error.
Even an end-of-side diagnosis can't make the rejected bytes usable.
Sections 4.3.4.6 and 4.5.3 of the [`SPC-3` draft](https://www.13thmonkey.org/documentation/SCSI/spc3r23.pdf) define the fixed format and its length field.
The bridge requires a current response, both diagnostic code bytes within the declared data, and the expected byte count up to the 18-byte allocation.
Only a zero sense key with the end-of-medium bit set can finish a side.
Code `3/80/13` permits a retry of the same read only without new image data.
Section 8.3 specifies a 100 ms pause for that retry.
For `BUSY`, [section 8.1](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L605-L607) calls for a short pause.
The [host clock](../crates/vens-net/src/host.rs) requests 100 ms in both cases.
The host permits 100 retries per busy command and 100 retries for a temporary lack of data.
The end command gets its own busy retries even after a read reaches its limit.

[Section 8.4](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L672-L700) locates the real height at offset `+12` in the 32-byte measurement body.
A 34-byte response puts two bytes before the body.
The notes don't define the values of the extra bytes.
The host checks image identifiers only on image reads.
Neither the padded height at `+4` nor the second measurement at `+24` gives the correction.
The reported height must fit in a nonzero 16-bit field and can't exceed the height in the received frame.

The scanner supplies one eight-bit baseline image per side.
Before publication, the host applies Annex B of `ITU-T T.81` to the [frame header](https://www.w3.org/Graphics/JPEG/itu-t81.pdf#page=39) and [scan headers](https://www.w3.org/Graphics/JPEG/itu-t81.pdf#page=41).
Each component must have a distinct label and appear in exactly one scan.
Components in the same scan must follow frame order and use at most ten data units per interleaved group.
The order concerns the positions in the frame, so labels 255, 0, and 3 can occur in that order.
The ten-unit limit doesn't apply when a scan carries only one component.

[Section B.1.1.2](https://www.w3.org/Graphics/JPEG/itu-t81.pdf#page=35) permits extra `FF` bytes before a marker.
The host expects the image to start with `FF D8`.
[Figure B.5](https://www.w3.org/Graphics/JPEG/itu-t81.pdf#page=43) identifies the tables and other segments allowed before the frame or a scan.
The host skips their contents by length because a comment can contain marker bytes.
The scanner profile requires the height in the frame header.
Once the last scan ends, the host expects the end marker and refuses another table or comment.
Only zero padding may follow the end marker.

[Table B.7](https://www.w3.org/Graphics/JPEG/itu-t81.pdf#page=47) fixes the restart interval segment length at four bytes.
The interval starts at zero and stays in effect until another definition replaces it.
Zero disables restart markers.
[Section B.2.1](https://www.w3.org/Graphics/JPEG/itu-t81.pdf#page=38) starts the sequence at `RST0` for each scan and wraps from `RST7` to `RST0`.
The host requires data on each side of a restart marker.
It doesn't decode pixels, validate coding table contents, or count the coded units between restart markers.

## When the job ends

[Section 8.5](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L702-L718) explains why an empty top chute can coexist with more sheets in the feeder.
Only `3/80/03` after a feed request or the initial read of a front without data can finish the stack.
A missing back fails the job.
The end command can itself report `CHECK CONDITION`.
[Section 8.1](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L583-L607) then calls for a sense request.
The host preserves the first failure even if the connection drops during cleanup.
It never issues a second end command in response to the diagnosis.
If a sense request itself returns `CHECK CONDITION`, the host stops asking for diagnostics on that command.

If the destination can't store a fragment or save a completed image, the host stops reading.
It requests any outstanding sense data before sending the end command.
Ending a failed job without another feed request is host policy.
Neither a successful diagnosis nor a connection failure during cleanup can replace the storage error.

[Section 8.6](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L720-L741) describes how stopping a job can leave sheets in the path or eject unscanned sheets.
Use the saved images and the original stack to decide which sheets to reload.

[Section 8.7](https://github.com/zer0pwned/ix1300-wifi/blob/22b4592ec965e601295ce49f584ecca3d43019cb/PROTOCOL.md#L743-L755) reports a paper jam for `3/80/01`.
The authors mark `3/80/02` and `3/80/07` as unverified on the iX1300.
The [iX500 notes](https://github.com/mzyy94/AirScap/blob/177fdaec3416280acfc278e6408b41e6c7a2bbe6/protocol.en.md#L675-L706) suggest a feeder cover or overlapping sheets.
The commands report the codes and suggest [checking the feeder](https://www.pfu.ricoh.com/imaging/downloads/manual/cloud_ios/ix1300/en/troublecloudmobile/topic/msg_cover_open_ix500.html) or [separating the sheets](https://www.pfu.ricoh.com/imaging/downloads/manual/ss_webhelp/en/help/webhelp/topic/tb_multi_detect.html?model=ix1300).
The bridge reports [diagnostic hints](escl-client-behavior.md#job-status) for both codes.
It sends `ScannerAdfDoorOpen` for `3/80/02` and `ScannerAdfMultipickDetected` for `3/80/07`.
A file count can't identify the next physical sheet after a possible overlap.

## What reaches the client

The `vens scan` command preserves each completed image and refuses to overwrite an existing file.
Button capture discards an unfinished document.
If the scan finishes but the scanner fails to release the reservation, button capture still tries to save the complete PDF.
For [eSCL clients](escl-client-behavior.md), the bridge keeps the ordered prefix through the first missing page.
If page four fails, a duplex client can still retrieve the first three.
The next request gets HTTP 409 and the job reports `Aborted`.
A complete six-side scan ends with `Completed` and HTTP 404.
These responses reflect the bridge's client compatibility policy.

## How to check the interpretation

Run `mise x -- cargo test --locked -p scan-specification` to compare the rules with the recordings without linking the driver.
The [dependency check](../verification/scan/tests/isolation.rs) rejects runtime, build, and test dependencies across all targets.
The [recording tests](../crates/vens-core/src/job/specification/recordings.rs) decode the redacted bytes independently.
They check the same redacted addresses, time, and trigger port across all three recordings.
Tests change one fact at a time, such as the page number, the sequence number, or the measured height.
Run `mise x -- cargo test --locked --release -p scan-specification --lib -- --include-ignored` for 66,214 [single changes to the recordings](../crates/vens-core/src/job/specification/recordings.rs).
Each replay flips one outgoing bit, flips one bit in a reply's result or command status, or substitutes one page or sequence byte.
The identifier checks try every other value even on temporary replies with a prefix but no image data.
The identifier checks skip the 34-byte payloads of busy responses.
The [request rules](../crates/vens-core/src/job/specification/requests.rs) interpret both the recorded requests and the commands that the driver encodes.
Two accepted settings payloads for the same setup command must agree in every byte.
The [command proofs](../crates/vens-core/src/job/specification/frames.rs) compare the decoded operation with the byte layout required for each of ten operations.
Two commands for the same operation, page, and sequence may differ only in the sender's MAC and IPv4 addresses.
Separate checks bind both addresses to the sending host.

Run `mise x -- just prove scan-specification` to replay all substitutions and prove the [rules](../crates/vens-core/src/job/specification/proofs.rs) independently.
For every input in scope, exactly one predicate must hold.
Two matching predicates fail even when both choose the same action.
An independent bit count checks the selector for all combinations of matching predicates in each table size.
The diagnosis proof checks when the reservation and command permit a sense request.
It also checks that the image, end, and cleanup rules agree on when to request one.
The feeder rules require a current, correctly sized sense reply with the exact key, code, and qualifier for each notice.
The proof fixes the host's interpretation of the two unconfirmed qualifiers and leaves their firmware meanings open.
Run `mise x -- just prove` to include the [driver comparison](../crates/vens-core/src/job/refinement.rs).
The comparison checks the requested operation, stored data, retry state, and next side.
A decreasing integer bounds the transitions within a side if each command, wait, and storage operation returns.
The argument doesn't bound network latency or the number of sheets in a stack.
See the [release checks](releases.md#what-the-local-checks-cover) for the input ranges and transfer limits.
