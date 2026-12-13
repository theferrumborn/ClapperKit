# Optional audio decoder: third-party license and source notice

The default-off `rve-audio/decode` feature uses the published Symphonia 0.6.1 family listed below. Its selected features are PCM/WAV, FLAC, MP3, Vorbis and Ogg. Format-specific behavior and resource limits require separate validation.

Symphonia source identifies **Copyright (c) 2019-2026 The Project Symphonia Developers**. Preserve that and all other original per-file notices. A byte-identical copy of the selected published packages' common [MPL 2.0 license](licenses/Symphonia-MPL-2.0.txt) is included here; its SHA256 is `c76f740d1521b9bed9ca7a04ad526c310493c62621b1341d623b431736533b30`. The license was copied from the SSD Cargo source for **0.6.1**, not a mutable GitHub default branch or an older release.

## Precisely scoped dependency policy

`deny.toml` permits MPL-2.0 for these ten names at exact version 0.6.1 and the two verifier dependencies below. The current cargo-deny PackageSpec form `crate = "name@0.6.1"` means an exact version, as documented in the [official Package Specs reference](https://embarkstudios.github.io/cargo-deny/checks/cfg.html#exact). The [license exception configuration](https://embarkstudios.github.io/cargo-deny/checks/licenses/cfg.html#exceptions) adds no blanket MPL permission. A different name or version needs fresh review. Existing advisory ignores are unchanged; no native-code, assembly or external-codec exception is granted.

The independently authored engine remains MIT/Apache-2.0. MPL obligations attach to covered source files, including future modifications to those files. For executable distribution, recipients must be told how to obtain corresponding covered source, and source notices/license must be preserved. This follows [MPL sections 3.1-3.4](licenses/Symphonia-MPL-2.0.txt) and the [Mozilla FAQ, questions 8-11](https://www.mozilla.org/en-US/MPL/2.0/FAQ/).

## Exact corresponding published source archives

All checksums below were verified against the official Cargo registry records and actual cached archive bytes. The 129 selected library source/license files were also compared byte-for-byte with those archives; none is locally modified. Full file digests and verification scope are recorded in `research/evidence/audit-phase2-symphonia-source-manifest.json`.

| Package | Exact source | SHA256 of published .crate archive |
|---|---|---|
| `symphonia` | [0.6.1 source archive](https://static.crates.io/crates/symphonia/symphonia-0.6.1.crate) | `a7edef6a96b696d4e0cab5ee9ebb7ca155ed95f30a6b45bbb8b97d2727f02424` |
| `symphonia-bundle-flac` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-bundle-flac/symphonia-bundle-flac-0.6.1.crate) | `6405d5c34ff6f8f7ca08a4101efe66d21e180f7322ef9359900a0e55698a7892` |
| `symphonia-bundle-mp3` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-bundle-mp3/symphonia-bundle-mp3-0.6.1.crate) | `98ea5ffc8716bff677dfb3b01b420c7b758de901a72b8c330bf2040ab74b4add` |
| `symphonia-codec-pcm` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-codec-pcm/symphonia-codec-pcm-0.6.1.crate) | `e04ba75686acbe43542fdd374571195f0530c0b7785ca25cc6840e9c6c4b6eea` |
| `symphonia-codec-vorbis` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-codec-vorbis/symphonia-codec-vorbis-0.6.1.crate) | `73d90b4fcf796137cc683c538282804ff9629f8ad9dbfd881fcbba331ac4e986` |
| `symphonia-common` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-common/symphonia-common-0.6.1.crate) | `2acc3fcc18ec9b8cdd48614e259c4cf0d27b71d41e5d9b120b42c5adab12d7c4` |
| `symphonia-core` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-core/symphonia-core-0.6.1.crate) | `01c412864d599d4750d0c3d684d7e093ec05e5309681ef5252cc1096a437f6e0` |
| `symphonia-format-ogg` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-format-ogg/symphonia-format-ogg-0.6.1.crate) | `0b5495e7f7e3c7035328d82b6d6e377eef289bb0c4105bdeb557fc93a833f994` |
| `symphonia-format-riff` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-format-riff/symphonia-format-riff-0.6.1.crate) | `1ff70929083a8c1a5f6cd7c904b6071c7914ad04739b510c2f7239dfc9b7dabe` |
| `symphonia-metadata` | [0.6.1 source archive](https://static.crates.io/crates/symphonia-metadata/symphonia-metadata-0.6.1.crate) | `83713a97705d77bdef7cdbc0768fd6e5a54e4cd7e48d60a806ae85639e2c87c6` |


These are immutable-version upstream source locations and provenance records. Their presence is not a claim that a release source bundle has already been assembled or that future upstream hosting alone fulfills a distributor's obligations.

## Release gate for decode-enabled binaries

Before distributing any binary containing this feature, assemble or otherwise make accessible its exact corresponding MPL-covered source, any covered-file patches, original notices and the copied license. Include a recipient-facing source-availability notice with a working location; verify that location and its contents for that release. Retain the exact version/checksum manifest, and preserve recipients' MPL rights if the executable uses other terms. Future modifications to covered files must remain available under the applicable license terms.

A later local source-only bundle captures and checks the selected published 0.6.1 sources, but is not bound to a release executable or made available to recipients. **No decode-enabled release source bundle has been built or published by this adoption step.** Current Symphonia files are unmodified; future patches require an updated source record. Release packaging must close this gate before distribution. Default-off builds and default WAV processing do not imply this optional feature was shipped.


## Independent verifier

The verifier uses unmodified [symphonia-core 0.5.5](https://crates.io/api/v1/crates/symphonia-core/0.5.5/download) and [symphonia-codec-aac 0.5.5](https://crates.io/api/v1/crates/symphonia-codec-aac/0.5.5/download). Both are MPL-2.0. The links supply the corresponding source. Checksums are in Cargo.lock.
