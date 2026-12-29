# Privacy Policy for SeaMaestro (Light) and SeaMaestroCut

Last updated December 29, 2026

This policy covers SeaMaestro (SeaMaestro Light) and SeaMaestroCut,
the two Windows apps in the SeaMaestroResize project.
Both apps process files on your computer. You can use them offline
without an account. Neither app uploads your files to the developer or to
a cloud service for processing. SeaMaestroCut runs its background removal
model on your device.

## Files and metadata

The apps read the files and folders you specify, including file names,
images, documents, videos and embedded metadata. They use this information to
perform the operations you request. Rendering an SVG may also read installed
fonts and linked images in the SVG's folder or its subfolders. The SVG
renderer does not download images over HTTP or HTTPS. If you choose a
mapped drive or synced folder, Windows may retrieve files from that service.

In video mode, Windows Media Foundation decodes the selected local video.
The GIF, WebP or animated PNG contains the displayed images and playback timing. Audio is excluded.
A screen recording can show private messages, names or notifications.

In version 2.6.0, importing from Explorer at the source prompt (option `3`)
reads the list of copied files and folders from the clipboard. A paste
shortcut sent directly to the app can request the same import. Entering a
path alone does not ask the app to read the clipboard.

The apps can read camera settings and orientation to process photos.
By default, they do not copy the original EXIF data to the output. If you
enable `--exif`, supported outputs may retain personal information such as
GPS coordinates and the date a photo was taken. Check files before sharing
them. Removing metadata does not hide faces or text visible in an image.

## Storage and your choices

You control which files to process and where to save the results. You can
inspect or delete saved files in Windows. The apps use temporary files
during processing. Interrupted operations may leave temporary files behind.
SeaMaestroCut also keeps reusable runtime libraries in your local app data folder.

In version 2.6.0, selecting a language with `L` saves a short language code
in the app's local data for your Windows user account. Portable copies use
`%LOCALAPPDATA%\SeaMaestro\language.txt`. You can change the preference
with `L`. A language specified for a single job does not change it.

Access to these files depends on Windows and your folder permissions.
For private material, use a folder only you can access. If you use a network
share or a synced folder, its administrator or provider may have access
under that service's settings.

## Diagnostics and sharing

Neither app sends your files, personal information or usage analytics
to the developer. The developer does not collect, store or sell these
data through the apps. Console messages can include file names and
paths. Review them before sending a support request.

SeaMaestroCut disables ONNX Runtime telemetry at startup in the build
covered by this policy. Releases up to and including version 2.5.10
used the runtime's default settings, which may allow Windows to send
runtime diagnostics to Microsoft.

Windows and the Microsoft Store may separately collect installation and
crash diagnostics. You can review Windows settings under **Diagnostics &
feedback**. See the [Microsoft Privacy Statement](https://privacy.microsoft.com/privacystatement).

## Changes

If this policy changes, the updated version will be posted here with a
new date.

## Contact

For privacy questions or requests, contact Volodymyr Gumanyuk at
[seamaestro@proton.me](mailto:seamaestro@proton.me).
