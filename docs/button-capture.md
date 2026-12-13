# Scan to a folder with the Scan button

Connect the ScanSnap iX1300 to the local network and pair it once with ScanSnap Home.
Open the scanner cover and load paper in the top chute.
Start the daemon with the scanner's address and an existing writable output folder.

```sh
vens discover
vensd --address 192.0.2.7 --consume "/path/to/consume"
```

Replace the example address with the address that discovery reports.
Replace `/path/to/consume` with the folder where you want to save the PDFs.
The daemon checks write access before it starts.
When the daemon logs `waiting for the Scan button`, press Scan once.
Each press saves the front and back of every sheet to one Portable Document Format (PDF) file, in feed order.
The daemon takes a reservation while it waits and shares it with eSCL clients.
The worker discards any press notifications that arrive during a scan.
Use the scanner from ScanSnap Home after you stop the daemon and the scanner releases its reservation.

The button notifications use unauthenticated User Datagram Protocol (UDP) messages.
Run the bridge on a trusted network segment and restrict access to its UDP trigger socket to the scanner.

## Recover from an interrupted scan

Look for a log entry starting with `saved` and check the PDF at the reported path.
A release failure can still leave a complete PDF.
If the log says `the scanner fed no sheet`, check that the paper sits in the top chute.
If the scan failed before it finished, the daemon discards the partial document.
For a paper jam, follow the [ScanSnap instructions for removing a jammed sheet](https://www.pfu.ricoh.com/imaging/downloads/manual/ss_webhelp/en/help/webhelp/topic/tb_scan_jam_howto.html).
For `3/80/02`, check the [top of the document feeder](https://www.pfu.ricoh.com/imaging/downloads/manual/cloud_ios/ix1300/en/troublecloudmobile/topic/msg_cover_open_ix500.html) and close it if necessary.
For `3/80/07`, check for overlapping sheets and [fan the stack before reloading it](https://www.pfu.ricoh.com/imaging/downloads/manual/ss_webhelp/en/help/webhelp/topic/tb_multi_detect.html?model=ix1300).
The [scan rules](scan-rules.md#when-the-job-ends) explain the limits of both diagnoses.
Reload the full stack in the original order and wait for the button prompt before scanning again.
For a size limit error, split the stack into smaller batches.
A button scan accepts up to 128 duplex sheets and 256 MiB of compressed image data in total.
If the destination disappears during a scan, restore write access and check the available disk space before scanning again.

## Import documents automatically

Use the Paperless-ngx consumption directory as the output folder for automatic import.
[Paperless-ngx usage](https://docs.paperless-ngx.com/usage/#the-consumption-directory)

On Unix, each new PDF gives read access to the account that runs `vensd`.
Run `vensd` and the Paperless-ngx consumer with the same effective user ID.
Grant that user permission to create and remove files in the consumption directory.
The daemon writes a temporary file with a `.part` suffix, then publishes the complete file under a unique `.pdf` name in the same directory.
Each image keeps its original orientation.

Without `--consume`, the daemon sends pages to eSCL clients and reserves the scanner for requested jobs.
To advertise the bridge on Linux, use the service definition from `vensd avahi-service` with Avahi.
The eSCL client notes cover supported operations and hardware checks.
[Client behavior](escl-client-behavior.md)
