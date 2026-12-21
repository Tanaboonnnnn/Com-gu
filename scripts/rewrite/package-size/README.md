# ComGu static release size baseline (Linux DEB only)

The **download** size is the length of the compressed .deb itself. **File bytes** are the sum of declared sizes of regular file members in its data archive, not disk allocation, Debian Installed-Size metadata, post-install size, process RAM, CPU or startup time. Directories, symlinks, hard links and other special members are not listed, followed or counted as file bytes. Existing-member duplicates or ambiguous paths are rejected. app.asar remains opaque: embedded components (e.g. Node runtime within Electron) cannot be sized independently here. Installer control archives and scripts are never executed or included in the data sum.

Reference: [ComGu v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7), source commit `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`. Source artifact: `ComGu-Linux-x64.deb` (amd64). Use the **expected** SHA-256 from trusted release evidence, not one calculated from an arbitrary local file. The test fixture and tool use no network; Python 3.11+ and dpkg-deb are required. No dependency installation, package extraction, project scripts, GUI, service or tunnel launch.

```sh
python3 -B -m unittest -v test_package_size
python3 -B package_size.py /path/to/ComGu-Linux-x64.deb --sha256 8d35dbf78456797ded7e69055566abcd9a6510b298231d4f1fedbae9d7aa2f6a
```

This prints JSON only after successful decoding/digest verification; consume only with exit status 0. Store the result as a separate file if desired. Totals and ties use exact bytes; top 30 order is descending bytes, then ascending normalized POSIX path. A short synthetic package returns only as many regular files as exist.

## How to read the measurements

Each regular file has **one** component based on a path or exact-name rule in package_size.py. Chromium locales and fixed runtime resources are separate from Electron executable, licenses and notices. A file in resources/tunnel is a tunnel resource even if it is a manifest rather than an executable. MXC includes every file in the exact unpacked @microsoft/mxc-sdk package, not any path merely containing “mxc”. libvips includes the actual @img/sharp-libvips-* package and external notice; the two JS bindings with “libvips” in their basenames stay in the sharp wrapper component. Unknown paths remain in other buckets instead of being guessed. Per-file hints across other packages/platforms require revalidation of these v4 Linux rules.

The **foreign-OS candidates** are a separate, overlapping view. Within this Linux package, .exe/.dll (usually Windows) and .dylib (usually macOS) basename suffixes are flags, not executable-header checks or proof they can be removed. No architecture is inferred from names or from x64 directories; paths without those suffixes may still target a different platform. Cross-architecture detection, dependency reachability, removal and sandbox capability tests are **NOT_RUN**.

## Checked result

`baseline-linux-x64.json` contains the result for the reference payload. 146,128,528 download bytes; 225 regular files / 472,834,970 uncompressed regular file bytes; 58 nonregular archive entries skipped. The 30th entry is wxc-wslc-daemon.exe (1,396,032 B). All 10 Windows-suffix candidates (26,044,552 B) are inside MXC; do **not** add their bytes to the overall component total. Measurements are static. No other architecture, install, compatibility, performance or runtime claim is established by this analyzer.
