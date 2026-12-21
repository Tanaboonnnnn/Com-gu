# ComGu v4.1.7 Windows x64 static installer baseline

Reference: [v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7), source commit `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`. This Phase 2 slice is for the checksum-matched `ComGu-Setup-x64.exe` asset only. Reference `electron-builder.yml` targets NSIS with `buildUniversalInstaller: false`; this analyzer deliberately recognizes the reference release's non-solid NSIS envelope layout, not every NSIS installer.

| Measurement | Status | Exact value |
|---|---|---:|
| Public installer download size | PASS | 158,675,697 bytes |
| Stored compressed application 7-Zip archive | PASS | 157,825,228 bytes |
| Other installer envelope bytes (not inventoried as application files) | PASS | 850,469 bytes |
| Logical uncompressed regular file bytes from application archive entries | PASS | 528,981,524 bytes |
| Application archive regular files | PASS | 231 |
| Application archive directories excluded | PASS | 45 |
| Installed disk usage incl. uninstaller/shortcuts/registration/cache | NOT_RUN | n/a |
| Runtime occupancy (idle/peak RAM, CPU, handles, loaded libraries) | NOT_RUN | n/a |
| Runtime latency, live integrations, upgrade and rollback | NOT_RUN | n/a |

`baseline-windows-x64.json` publishes a file-only Top 30, all 231 archive regular entries, disjoint component totals, and advisory cross-OS aliases. Logical uncompressed bytes describe archive metadata, **not** extracted disk use. They do not include block allocation, installer-generated material, WebView system dependencies, optional downloads, installer temporary files, app data or logs. The remainder of the installer outside the application archive is not itself reported as usable code or overhead that could be removed.

Large known components: ComGu.exe (Electron executable, 235,649,536 B, includes the embedded Node runtime; no independent Node size measured), packaged tunnel files (60,362,394 B, including cloudflared and tunnel-client), MXC's exact unpacked package directory (38,413,277 B), two libvips native DLLs (19,351,552 B, Sharp wrapper + its notices tracked separately), the opaque app.asar (17,609,742 B), and Tailscale LocalAPI files (8,939,571 B including their notice). Electron runtime resources/locales/licenses have their own disjoint tags. The bundled Gemini gateway is counted by exact directory. Path rules do not imply which providers are available in live profiles or allowed to be removed. The #30 file is `locales/bn.pak`, 1,461,088 B.

The MXC names `lxc-exec` and `unix-test-proxy` (11,805,192 B combined) are foreign-OS **filename clues**; this does not verify executable headers, cross-architecture bytes, runtime use, WSL need, or safe removal. Each is already included in its MXC subtotal. No other architecture claimed.

## Reproduce offline

Use Python 3.11+ and a trusted host-supplied libarchive supporting 7z. On this host: libarchive 3.7.4, binary SHA-256 recorded in JSON. Never select a reader supplied by the installer. The cached public installer and its original `SHA256SUMS.txt` were reused; no new download needed. `--sha256` must come from trusted release evidence.

```sh
python3 -B -m unittest -v test_package_size_windows
python3 -B package_size_windows.py /path/to/ComGu-Setup-x64.exe \
  --sha256 7e0f1bf95ea6b35314cc9c2cbebe9af7c5b9d88e23d37a029065545c26454188 \
  --system-libarchive /usr/lib/x86_64-linux-gnu/libarchive.so.13
```

The verifier maps the EXE privately and checks its full SHA-256 before interpreting headers. It walks bounded NSIS records, selects the single uncompressed NSIS record whose content is a 7-Zip application archive, validates the archive length/offsets and its two header CRCs, then asks the host decoder for archive entry metadata only. Absolute/parent/duplicate regular file names are rejected. EOF is required, and the installer digest is rechecked after decoding. There is no extraction, invocation of Windows or its installer scripts, installation, runtime/API measurement, external credential access, or network activity.
