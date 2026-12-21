# 4.1.7 baseline: static artifacts

Base: v4.1.7 at `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`.
Linux x64 DEB: 146,128,528 bytes; SHA-256
`8d35dbf78456797ded7e69055566abcd9a6510b298231d4f1fedbae9d7aa2f6a`
verified before inspection. DEB regular-file payload: 472,834,970 bytes across
225 files, excluding filesystem block overhead and external dependencies.
Metadata Installed-Size: 461,752 KiB, not a native install measurement.
Windows x64 setup: 158,675,697 bytes, independently hashed against official
manifest. Nonexecuting NSIS/7z metadata inventory: 231 regular application
files, 528,981,524 logical file bytes, 157,825,228 compressed archive bytes.
The Windows analyzer and Top 30 are under
`scripts/rewrite/package-size/windows/`. Neither total is an installed
occupancy measurement. Native desktop metrics and v5 upgrade are NOT_RUN.

Linux packaging breakdown: Electron executable 221,097,208 B (embedded Node
and browser engine are not separately measurable from that file table);
bundled tunnel directory 59,716,350 B; MXC SDK paths 38,413,277 B; libvips
paths 18,727,093 B. The x64 DEB contains some Windows-named payloads (all
.exe/.dll rows total 26,044,552 B); classify their actual use before dropping
anything, and do not confuse OS pruning with existing architecture filtering.

## Top 30 regular files, Linux x64 DEB

```text
221097208	./opt/ComGu/comgu
38985263	./opt/ComGu/resources/tunnel/cloudflared
20476066	./opt/ComGu/resources/tunnel/tunnel-client
19956019	./opt/ComGu/LICENSES.chromium.html
18699288	./opt/ComGu/resources/app.asar.unpacked/node_modules/@img/sharp-libvips-linux-x64/lib/libvips-cpp.so.8.18.7
17609211	./opt/ComGu/resources/app.asar
10876560	./opt/ComGu/icudtl.dat
9478968	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/wxc-exec.exe
9096224	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/lxc-exec
7422290	./opt/ComGu/resources.pak
6454208	./opt/ComGu/libGLESv2.so
5408904	./opt/ComGu/resources/rg/rg
5406520	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/wslcsdk.dll
4652776	./opt/ComGu/libvk_swiftshader.so
2731752	./opt/ComGu/libffmpeg.so
2708968	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/unix-test-proxy
2484928	./opt/ComGu/libvulkan.so.1
2106688	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/plm.exe
1877584	./opt/ComGu/chrome_crashpad_handler
1785656	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/wxc-test-proxy.exe
1676714	./opt/ComGu/locales/ml.pak
1670046	./opt/ComGu/locales/ta.pak
1634235	./opt/ComGu/locales/kn.pak
1563456	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/wxc-windows-sandbox-daemon.exe
1544794	./opt/ComGu/locales/te.pak
1504900	./opt/ComGu/locales/hi.pak
1445696	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/wxc-windows-sandbox-guest.exe
1437189	./opt/ComGu/locales/bn.pak
1419600	./opt/ComGu/locales/gu.pak
1396032	./opt/ComGu/resources/app.asar.unpacked/node_modules/@microsoft/mxc-sdk/bin/x64/wxc-wslc-daemon.exe
```

## Linux headless baseline limitations

The public Linux x64 v4.1.7 CLI archive was independently verified against its
release SHA-256 `3daa5f97f18dd7208887dcda558194ba3714a5f5acc4459d931a62ad3657bcf8`.
Local CLI owner smoke with the shipped test script and a fresh disposable profile
did not reach ready on the development worker. A separate inert Unix socket
probe returned EPERM from the same worker before any application requests.
This does not diagnose a product defect; it means no local CLI-ready timing
data. Run that baseline side by side with v5 on a native CI runner that permits
Unix domain sockets. The loopback HTTP contract harness is separate and ran.
