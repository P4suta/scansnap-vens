# Scan from the command line or a client

## Install the commands

Choose the archive for your platform when the [release](https://github.com/P4suta/scansnap-vens/releases) provides one.
The Linux archive targets x86-64 on Ubuntu 24.04, and the macOS archive targets Apple silicon.
The Windows ZIP targets x64 on Windows 10 or later and contains `vens.exe` and `vensd.exe`.
Unpack the archive and place the two commands in a directory on your path.
For a source release, use the [source installation commands](../README.md#installation).

## Find the scanner

Connect the ScanSnap iX1300 to your local network and pair it once with ScanSnap Home.
Open the cover and run the discovery command.

```sh
vens discover
```

Replace `192.0.2.7` in the examples with the reported IPv4 address.
If a broadcast search finds no scanner, use the address from your router.
Load the stack in the top chute.
Check the paper path and registration before scanning.

```sh
vens status --address 192.0.2.7
```

Look for `paper: top chute` and `registered host: present`.
If the scanner is busy, finish the current job or stop the program holding the reservation.
A bridge running with `--consume` holds a reservation while it waits for a button press.

## Save one image per side

```sh
vens scan "./Scans" --address 192.0.2.7
```

The command creates a `YYYYMMDD-HHMMSS` subfolder and prints the paths in feed order.
The first sheet produces `sheet-001-front.jpg` and `sheet-001-back.jpg`.
Existing files stay intact.
If the subfolder already exists, wait a second before trying again.
Use `vens scan -- -scans` for a folder named `-scans`.

If a scan stops, keep the completed files.
When the error message gives a sheet number, resume with that sheet.
If the last file is `sheet-002-front.jpg`, reload sheet 2 and all later sheets.
The retry starts numbering at 1 in a separate subfolder, so keep only one copy of the repeated front.
If the release or trace write fails and the command reports all images saved, keep the files without scanning again.

If the scanner reports `3/80/07`, check for overlapping sheets.
Compare the saved images with the originals and resume with the first missing or incomplete sheet.
If it reports `3/80/02`, check the top of the document feeder and close it if necessary.
The [scan rules](scan-rules.md#when-the-job-ends) explain why these codes suggest possible causes.

For diagnostics, `vens --version` and `vensd --version` print the installed versions.
Use `--trace` only with a new file in a private folder.
A trace contains image data and device identifiers.
Keep raw traces out of bug reports.

## Share the scanner with eSCL clients

```sh
vensd --address 192.0.2.7
```

Run the bridge on a trusted network.
The scanner address selects the device to contact.
Clients connect to the computer running `vensd` on port 8090 at `/eSCL`.
Use `--port` to select another port and update the advertised port to match.

To save a single PDF per stack, follow the [Scan button guide](button-capture.md).
The same daemon can serve eSCL clients while it waits for the physical button.

### Recover a client scan

If a client reports an input/output error, check the files it saved and the `vensd` log.
A client can count a page it couldn't save.
For `DoubleFeed`, compare the files with the originals to find the first missing side.
For `PageMismatch` or `SequenceMismatch`, keep the complete sheets and reload from the first incomplete sheet.
Use a separate output folder for the retry.

On Linux, if `scanimage` reports a read error and the page log says `components 1`, try `--mode Gray` when grayscale output is acceptable.
To save `.jpg` files without color conversion, stop the bridge and use [`vens scan`](#save-one-image-per-side).
The [client notes](escl-client-behavior.md#linux-batch-scans) explain which messages can also appear at the end of a successful batch.

## Advertise the bridge

On Linux, run `vensd avahi-service` to generate the service definition for Avahi.
Save the output as a `.service` file in `/etc/avahi/services` on the bridge host.
On macOS, advertise the bridge with Bonjour from the command below.

```sh
dns-sd -R "ScanSnap iX1300 (vensd)" _uscan._tcp local 8090 \
  txtvers=1 vers=2.0 rs=eSCL 'ty=ScanSnap iX1300' \
  uuid=9ff23966-94ee-48d8-9284-1e1e09ff7271 pdl=image/jpeg cs=color is=adf duplex=T
```

On Windows, use the following PowerShell command for button capture.
Substitute the scanner's address and an existing writable folder.

```powershell
vensd.exe --address 192.0.2.7 --consume "$env:USERPROFILE\Documents\Scans"
```

The daemon registers the eSCL service with Windows after it starts listening.
If it reports a registration error, clients can use the bridge address and `/eSCL` path directly.

The client notes explain how Image Capture and sane-airscan use the bridge.
[eSCL client behavior](escl-client-behavior.md)

Run the workspace checks with `mise x -- just check`.
[Prepare and publish a release](releases.md)
