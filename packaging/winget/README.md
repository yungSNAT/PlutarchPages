# Windows Package Manager (WinGet) manifest

This directory holds the multi-file WinGet manifest for
`yungSNAT.PlutarchPages` matching the `microsoft/winget-pkgs` layout
(`manifests/y/yungSNAT/PlutarchPages/<version>/`).

## Local validation

```powershell
winget validate --manifest packaging\winget\manifests\y\yungSNAT\PlutarchPages\0.24.4
```

## Updating for a new release

1. Copy the previous version directory to the new `<version>` folder.
2. Update `PackageVersion`, `ReleaseDate`, `ReleaseNotesUrl`, `LicenseUrl`
   (tag `v<version>`), `InstallerUrl`, `InstallerSha256` (from
   `SHA256SUMS.txt`, uppercase hex) and each architecture's `ProductCode`
   (from the published MSI `Property` table; 4 occurrences per architecture
   across the `user` and `machine` installer nodes and their
   `AppsAndFeaturesEntries`). `UpgradeCode` stays
   `{9752B036-9C6C-4784-871E-5682F0380848}`.
3. Validate with `winget validate` and copy the directory into a
   `microsoft/winget-pkgs` pull request (requires signing the Microsoft CLA
   on first submission).
