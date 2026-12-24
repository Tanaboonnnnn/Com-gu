<div align="center">
  <img src="artwork/comgu-logo.jpg" width="96" alt="ComGu logo" />
  <h1>ComGu</h1>
  <p><strong>ให้ ChatGPT ทำงานกับเครื่องของเราได้จริง โดยยังคุมสิทธิ์และขอบเขตไว้ที่เครื่องเรา</strong></p>
  <p>Files · Terminal · Native Core · Desktop control</p>
  <p>
    <a href="../../releases/tag/comgu5-5.0.1"><strong>Download</strong></a>
    · <a href="#quick-start">Quick start</a>
    · <a href="#security-model">Security</a>
    · <a href="#build-from-source">Build</a>
  </p>
</div>

## ComGu คืออะไร

ComGu 5.0.1 คือ native rewrite ของ ComGu: Core เขียนด้วย Rust/Tokio, CLI เป็น native (Rust) และ desktop เป็น Tauri 2 บาง ๆ ที่ใช้ system WebView — ไม่มี Electron หรือ Node.js ใน production Core

ComGu เป็น desktop bridge ที่ออกแบบให้ ChatGPT และ Gemini (ผ่าน gateway) เชื่อมกับเครื่องพัฒนาแบบควบคุมได้ผ่าน MCP โดย Core เป็นคนถือสิทธิ์จริงทั้งหมด ไม่ใช่เว็บ ChatGPT เอง: approved roots, read-only mode, local control channel และ OS confinement ถูกบังคับที่ฝั่ง Core

v5 เป็น clean install แยกจาก v4.1.7 — ไม่มี install-over และไม่มี v4→v5 migration; artifacts ยัง unsigned และไม่มี auto-update; macOS เป็น Core-only ใน V1 (ไม่มี macOS installer)

## Download

ComGu 5.0.1 เผยแพร่ที่ release tag [`comgu5-5.0.1`](../../releases/tag/comgu5-5.0.1) โดยมี artifact สำหรับ Windows x64 และ Ubuntu 24.04 amd64:

| Platform | Asset | Notes |
| --- | --- | --- |
| **Windows x64** | [ComGu5.msi](../../releases/download/comgu5-5.0.1/ComGu5.msi) | Per-user MSI (`InstallScope="perUser"`, `InstallPrivileges="limited"`) ติดตั้ง `ComGu5Desktop.exe` ไว้ที่ `%LOCALAPPDATA%\ComGu5NativeProgram` — แอปเดียวที่ host Core ไว้ในตัว; ไม่มี shortcut, service, elevation หรือ auto-upgrade |
| **Ubuntu 24.04 amd64** | [comgu5_5.0.1_amd64.deb](../../releases/download/comgu5-5.0.1/comgu5_5.0.1_amd64.deb) | Package `comgu5` 5.0.1: `/usr/bin/comgu5-desktop`, desktop entry และ copyright — แอปเดียวที่ host Core ไว้ในตัว; `Depends` derive จาก qualified desktop role ELF กับ verified Noble sysroot |
| **Checksums** | [SHA256SUMS.txt](../../releases/download/comgu5-5.0.1/SHA256SUMS.txt) | SHA-256 ของทุก asset ใน release เดียวกัน — ตรวจก่อนรัน |
| **SBOM (Windows)** | [comgu5-windows-x64.cdx.json](../../releases/download/comgu5-5.0.1/comgu5-windows-x64.cdx.json) | CycloneDX-style SBOM พร้อม MSI identity และ MSI authoring source hashes |
| **SBOM (Linux)** | [comgu5-linux-x64.cdx.json](../../releases/download/comgu5-5.0.1/comgu5-linux-x64.cdx.json) | CycloneDX-style SBOM พร้อม `.deb` identity และ packaging metadata |
| **`.deb` receipt** | [comgu5_5.0.1_amd64.receipt.json](../../releases/download/comgu5-5.0.1/comgu5_5.0.1_amd64.receipt.json) | Build/readback receipt ของ `.deb` (control fields, derived `Depends`, role ELF hashes, archive members) |
| **macOS arm64** | [NOT_RUN-macos-arm64.txt](../../releases/download/comgu5-5.0.1/NOT_RUN-macos-arm64.txt) | macOS เป็น Core-only V1 — ไม่มี macOS packaging หรือ installer ในรุ่นนี้ |

### วิธีติดตั้งและตรวจสอบ

1. ดาวน์โหลด asset ที่ต้องการกับ `SHA256SUMS.txt` ไว้ในโฟลเดอร์เดียวกัน
2. ตรวจ checksum ก่อน: `sha256sum -c SHA256SUMS.txt` บน Linux หรือเทียบ `Get-FileHash -Algorithm SHA256` บน Windows
3. **Windows x64**: รัน `ComGu5.msi` ด้วยบัญชีผู้ใช้ปกติ (per-user ไม่ต้อง elevate) แล้วเปิด `ComGu5Desktop.exe` (ห้าม **Run as administrator**) — แอปเดียวนี้ host Core ไว้ในตัวและเปิดที่หน้า Connections ซึ่งพาไปตามขั้นตอน setup
4. **Ubuntu 24.04 amd64**: `sudo apt install ./comgu5_5.0.1_amd64.deb` (หรือ `sudo dpkg -i` แล้ว `sudo apt-get -f install`) ก่อนเปิด `comgu5-desktop` ต้อง pre-admit `COMGU_V5_DATA_HOME` เป็น absolute, owned, non-symlink, mode-0700 directory ที่มี literal `comgu5` component (ไม่มี default, XDG หรือ v4 fallback) — เปิด `comgu5-desktop` ได้เลยเพราะแอป host Core ไว้ในตัว; ถ้าต้องการต่อกับ Core แยกที่รันอยู่แล้ว ให้เปิด `comgu5-desktop --profile <path>`
5. ถ้ายังต้องใช้ v4.1.7 ให้เก็บไว้ได้เลย v5 ใช้ชื่อ package, executable และ data แยกจาก v4

> Artifacts ของ v5 ยัง **unsigned** (ไม่มี code signing/notarization) ดังนั้น Windows SmartScreen หรือ package tool อาจเตือน และ **ไม่มี auto-update** — ต้องอัปเดตเอง

### ComGu-CLI

v5 มี native CLI อยู่ใน `native/crates/comgu-cli` (`version`, `status`, `start`, `stop`, `tui`) ซึ่ง build จาก native workspace และไม่ได้รวมอยู่ใน MSI/.deb ของ release นี้ — v5 ไม่มี npm package หรือ `install.sh`/`install.ps1` แบบ v4

## จุดเด่นของเวอร์ชันนี้

- **Native rewrite** — Rust/Tokio Core (`native/`), native ComGu-CLI และ thin Tauri 2 desktop ที่ใช้ system WebView (WebView2 บน Windows, WebKitGTK บน Linux); ไม่มี Electron หรือ bundled Node.js ใน production Core
- **Core tools** — `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin` สำหรับอ่าน ค้นหา แก้ไฟล์ และ terminal ใน approved roots
- **Approved roots + read-only** — `<profile>/settings.json` เป็นแหล่งตั้งค่าเดียวของ v5 (bounded 256 KiB, strict JSON, สูงสุด 32 canonical non-overlapping roots, 4 connection flags และ `read_only`); `read_only: true` ปิด mutating capabilities (`create`, `edit`, `move_file`, `delete_file`, `command`, `control`, `clipboard_write`) โดยยังอ่าน/ค้นหา/metadata/screen observation ได้
- **Authenticated local control** — per-profile lease, private Unix socket (`0600`) หรือ Windows named pipe, token 64-hex ต่อ frame และ bounded methods: `status`, `shutdown`, `activity.list`, `activity.detail`, `tools.state`, `connections.state`, `settings.summary`
- **OS-enforced confinement (opt-in)** — `comgu-confinement` มี policy validation และ fail-closed enforcement: Linux Landlock+seccomp+rlimits, Windows restricted token + Job Object + write-root ACL, macOS `UnsupportedPlatform`; ในรุ่นนี้ `ExecManager` เปิด confinement ผ่าน `ExecConfig::with_confinement` (ไม่ใช่ค่าเริ่มต้น)
- **Desktop UI แบบ v4** — 5 แท็บ (Home, Connections, Activity, Tools, Status) พร้อม bottom nav; เปิดแอปที่หน้า Connections ซึ่งพาไปตามขั้นตอน setup (เลือกโฟลเดอร์ที่จะแชร์, เริ่ม Core, เพิ่มใน ChatGPT, เชื่อม Gemini, tunnel routing แบบไม่บังคับ); ค่าเริ่มต้นเป็นธีมมืดพร้อมปุ่มสลับธีมสว่าง; เลือกภาษา EN/ไทยได้; layout responsive (stack ใต้ 900px) และหน้าตาเหมือนกันบน Windows และ Linux
- **Core + Desktop รวมเป็นแอปเดียว** — `ComGu5Desktop.exe` (Windows) และ `comgu5-desktop` (Linux) host Core ไว้ในโปรเซสเดียวกันบน installed/admitted profile (ไม่ต้องเริ่ม Core แยก); ปิดแอปแล้ว hosted Core จะ shutdown; การเปิดด้วย `--profile` ยังต่อกับ Core ภายนอกได้เหมือนเดิม
- **Desktop shell** — หน้า Home, Connections, Activity, Tools และ Status (สรุป settings กับ profile path อยู่ใน Status); webview ไม่แตะ local control pipe/token, CSP เป็น `default-src 'self'`, ไม่มี remote content
- **Durable jobs + Activity** — job store `v5-jobs.sqlite3` (SQLite) พร้อม startup recovery, Activity feed และ CLI TUI Jobs screen
- **Connection layer** — Gemini OAuth 2.1 loopback gateway, read-only Tailscale observer, zrok2 reserved-route adapter และ OpenAI tunnel-client supervisor เปิด/ปิดผ่าน `settings.json`; live provider accounts ยังเป็น NOT_RUN ในรุ่นนี้

## Quick start

### Windows x64

1. ติดตั้ง `ComGu5.msi` แล้วเปิด `ComGu5Desktop.exe` จาก `%LOCALAPPDATA%\ComGu5NativeProgram` ด้วยบัญชีผู้ใช้ปกติ (ห้าม Run as administrator) — installer ไม่มี shortcut และแอปจะ host Core ไว้ในตัวเมื่อยังไม่มี Core ที่รันอยู่
2. ถ้าเป็นครั้งแรก Core จะใช้ profile ที่ `%LOCALAPPDATA%\ComGu5NativeState` และอาจถาม **Set up ComGu 5...** ให้ยืนยันเฉพาะเมื่อต้องการค่าเริ่มต้น v5 ใหม่; Core จะเปิด local-control named pipe และ loopback MCP listener
3. แอปเปิดที่หน้า Connections ซึ่งแสดงขั้นตอน setup: เลือกโฟลเดอร์ที่จะแชร์, เริ่ม Core, เพิ่ม connector ใน ChatGPT, เชื่อม Gemini และ tunnel routing (ไม่บังคับ); หน้า Home, Activity, Tools และ Status แสดงสถานะจาก Core
4. แก้ `<profile>/settings.json` เพื่อกำหนด `approved_roots`, connection flags และ `read_only` (ดูรูปแบบด้านล่าง)

### Ubuntu 24.04 amd64

1. `sudo apt install ./comgu5_5.0.1_amd64.deb`
2. เตรียม profile directory แบบ explicit: absolute, owned, non-symlink, mode `0700`, มี literal `comgu5` component และไม่มี legacy `comgu` component; ตั้ง `COMGU_V5_DATA_HOME` ให้ชี้ไปที่ directory นั้นก่อนเปิด Desktop
3. เปิด `comgu5-desktop` — แอปจะ host Core ไว้ในตัวบน admitted profile และเปิดที่หน้า Connections; ปุ่ม Stop Core ส่ง authenticated `shutdown` ไปที่ Core
4. ถ้าต้องการให้ Desktop ต่อกับ Core แยกที่รันอยู่แล้ว (เช่น `comgu start --profile <path>` จาก native CLI) ให้เปิด `comgu5-desktop --profile <path>`

### `settings.json`

```json
{
  "version": 1,
  "approved_roots": [
    { "alias": "project", "path": "/home/user/project" }
  ],
  "connections": {
    "gemini_gateway": false,
    "tailscale": false,
    "zrok2": false,
    "openai_tunnel": false
  },
  "read_only": false
}
```

ไฟล์นี้ต้องเป็น regular non-symlink file ที่เจ้าของบัญชีถืออยู่, ไม่เกิน 256 KiB, strict JSON (ไม่มี unknown/duplicate field) และไม่มี secret ใด ๆ; ถ้าไม่มีไฟล์ถือเป็น unconfigured profile (ไม่มี approved roots, ไม่มี connections, read-write) และ v4 settings จะไม่ถูกอ่านหรือ import ในรุ่นนี้มีเพียง `gemini_gateway` ที่ restore saved pairing state จาก `<profile>/gemini/` ได้; `tailscale`, `zrok2` และ `openai_tunnel` ที่เปิดไว้จะรายงาน `refused` จนกว่าจะมี credential configuration

## MCP surfaces

Core เปิด MCP listener บน loopback (`127.0.0.1:0`, ephemeral port) โดยมี route token แยกต่อ surface ใน `mcp-routes.json`:

| Connector | ใช้ทำอะไร | Tools |
| --- | --- | --- |
| **ComGu Core** (`/mcp/core/<token>`) | files, search, patch, terminal | `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin` |
| **ComGu Desktop** (`/mcp/desktop/<token>`) | desktop observation/control | `observe`, `computer` — ในรุ่นนี้ Core ใช้ `UnavailableDesktopBackend` จึงยังไม่ list tools และคืน `TOOL_UNAVAILABLE` จนกว่าจะ wire driver |
| **ComGu Gemini** (`/mcp/gemini/<token>`) | combined surface สำหรับ Gemini gateway | Core tools + Desktop tools (`observe`, `computer`) ตาม capability ที่เปิดอยู่ (การเรียก Desktop tools ยังคืน `TOOL_UNAVAILABLE` จนกว่าจะ wire driver) |

`session` และ `agents` ไม่ได้ลงทะเบียนบน v5 Core surface — `tools/list` ไม่แสดงและ `tools/call` ตอบ `-32602 Tool <name> not found`; Dotmai ไม่มี transport แยกใน v5 และ `connections.state` รายงานเป็น `not_configured`

## Security model

ComGu ไม่ใช่ VM เต็มรูปแบบ สิทธิ์พื้นฐานยังเป็นสิทธิ์ของ user account ที่รันโปรแกรม แต่ v5 บังคับขอบเขตที่ Core:

- **Approved roots**: File tools เข้าถึงได้เฉพาะโฟลเดอร์ที่ประกาศใน `<profile>/settings.json` (alias + absolute canonical path, สูงสุด 32 รายการ, ไม่ทับซ้อนกัน) และผ่านการตรวจ canonical path/operation-time authorization ทุกครั้ง; `read_only: true` ปิด mutating capabilities (`create`, `edit`, `move_file`, `delete_file`, `command`, `control`, `clipboard_write`) โดยยังอ่าน/ค้นหา/metadata/screen observation ได้
- **MCP listener**: bind เฉพาะ loopback `127.0.0.1:0` พร้อม tokenized path แยกต่อ surface (`/mcp/core/<token>`, `/mcp/desktop/<token>`, `/mcp/gemini/<token>`), ตรวจ Host/Origin, จำกัด body (8 MiB default), strict JSON-RPC, exposure cache แบบ monotonic และ live guard ที่ตรวจสิทธิ์ปัจจุบันทุกครั้ง; การเข้าถึงจากภายนอกต้องผ่าน tunnel ที่ตั้งค่าไว้เอง
- **Local control**: Unix socket `control.sock` mode `0600` ใน profile directory mode `0700` หรือ Windows named pipe `\\.\pipe\comgu5-<hash>`; ทุก frame ต้องมี token 64-hex จาก `control.token`, reply ถูกจำกัดขนาด (state replies 16 KiB) และไม่มี secret/token/internal address/credential; method ที่ไม่รู้จักถูกปฏิเสธ
- **OS confinement (opt-in)**: เมื่อตั้ง `ConfinementPolicy` แล้ว การ prepare ต้องสำเร็จก่อน spawn child เสมอ — ถ้าไม่สำเร็จจะ refuse แบบ fail-closed ไม่มี fallback ไปเป็น unconfined child; Linux ใช้ Landlock + seccomp + rlimits, Windows ใช้ restricted token + Job Object + write-root ACL (read roots ยังตาม token ของ caller และ network denial ยังไม่ถูกบังคับบน Windows — เป็น best-effort ที่ระบุไว้), macOS คืน `UnsupportedPlatform`; PTY หรือ Job Object อย่างเดียวไม่ถือเป็น confinement
- **Desktop shell**: webview ไม่มีสิทธิ์เข้าถึง local control pipe/token (Core ที่ host ในตัวรันอยู่ในโปรเซส Rust ไม่ใช่ใน webview); เปิด JavaScript เฉพาะ packaged document ภายใต้ CSP `default-src 'self'`; navigation จำกัดที่ packaged document, ปฏิเสธ new window/permission/download, ปิด devtools และ global Tauri API; ไม่มี remote content
- **Credentials และ settings**: `settings.json` ไม่เก็บ credential/token/key/route/endpoint และไม่ import v4 settings; credential เป็นของ approved profile และ OS account; GUI adapter ไม่มี automatic provider, telemetry, browser หรือ update egress
- **Durable jobs**: job store `v5-jobs.sqlite3` อยู่ใน profile ที่ได้รับอนุญาต; startup recovery ไม่ replay mutation ที่ไม่รู้ผล และ `core.log` ไม่มี secret/token/credential

อย่า approve ทั้ง drive หรือ home/profile ทั้งก้อนถ้าไม่จำเป็น และควรใช้กับงานที่มี backup หรือ version control

รายละเอียดเพิ่มอยู่ใน [`docs/rewrite/SECURITY_MODEL.md`](docs/rewrite/SECURITY_MODEL.md) และนโยบายรายงานช่องโหว่อยู่ใน [`SECURITY.md`](SECURITY.md)

## Development

Native workspace อยู่ที่ `native/` (Rust/Tokio) และ desktop shells อยู่ที่ `apps/desktop-windows-v5` (Tauri 2, MSVC) กับ `apps/desktop-linux-v5` (Tauri 2, GTK/WebKit):

```sh
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo test --manifest-path native/Cargo.toml --locked --workspace
```

Workflow และข้อจำกัดของ dev loop อยู่ใน [`docs/rewrite/DEV_WORKFLOW.md`](docs/rewrite/DEV_WORKFLOW.md); v4.1.7 reference app (`src/`, `package.json`, `electron-builder.yml`) ยังคงอยู่ใน repo แต่ไม่ใช่ production Core ของ v5

## Build from source

Packaging ควรรันบน OS เป้าหมายจริง — `.github/workflows/v5-release.yml` ใช้ hosted runners แยกต่อ platform:

```sh
# Windows x64 Core (MSVC, feature internal-core-entry)
cargo build --release --locked --manifest-path native/Cargo.toml \
  -p comgu-windows-core-entry --features internal-core-entry --bin comgu-v5-core

# Windows x64 Desktop (Tauri 2, MSVC)
cargo build --release --locked --manifest-path apps/desktop-windows-v5/Cargo.toml --bin comgu-v5-desktop

# Linux x64 Core
cargo build --release --locked --manifest-path native/Cargo.toml \
  -p comgu-linux-core-entry --bin comgu5-core

# Linux x64 Desktop (Tauri 2, GTK/WebKit)
cargo build --release --locked --manifest-path apps/desktop-linux-v5/Cargo.toml --bin comgu5-desktop
```

ใน 5.0.1 ทั้ง MSI และ `.deb` ส่งเฉพาะแอป Desktop (Core hosted in-process); entry ของ Core ยัง build ได้จาก native workspace สำหรับโหมดแยกหรือ headless

MSI authoring อยู่ใน `native/packaging/windows-v5/` (WiX 3.14.1 `candle.exe`/`light.exe`) และ `.deb` recipe อยู่ใน `native/packaging/linux-v5/ubuntu24-amd64/` (`build-deb.sh` ใช้ `dpkg-deb`/`dpkg-shlibdeps`/`readelf` และ verified Noble sysroot) — ดูรายละเอียดใน [`native/packaging/windows-v5/README.md`](native/packaging/windows-v5/README.md) และ [`native/packaging/linux-v5/ubuntu24-amd64/README.md`](native/packaging/linux-v5/ubuntu24-amd64/README.md)

## Project status

ComGu 5.0.1 เป็น release ปัจจุบันของ v5 (tag `comgu5-5.0.1`) — Windows x64 MSI และ Ubuntu 24.04 amd64 `.deb` ถูก build และ verify โดย `.github/workflows/v5-release.yml`; artifacts ยัง unsigned และไม่มี auto-update

5.0.1 เพิ่ม desktop UI แบบ v4 (5 แท็บ: Home, Connections, Activity, Tools, Status; เปิดที่ Connections; ธีมมืดเป็นค่าเริ่มต้นพร้อมสลับธีมสว่าง; EN/ไทย; responsive) และรวม Core + Desktop เป็นแอปเดียว (single exe, Core hosted in-process)

v5 เป็น clean install แยกจาก v4.1.7 (ไม่มี install-over / v4→v5 migration) และ macOS เป็น Core-only V1 (ไม่มี macOS installer) — รายละเอียดและรายการ NOT_RUN อยู่ใน [`docs/rewrite/RELEASE_NOTES_V5.md`](docs/rewrite/RELEASE_NOTES_V5.md) และ [`docs/rewrite/RELEASE_READINESS.md`](docs/rewrite/RELEASE_READINESS.md)

การติดตั้ง/เปิดแอป/เชื่อมต่อ provider จริง (ChatGPT, Gemini, Tailscale, zrok2, OpenAI tunnel) และ Desktop automation ยังเป็น NOT_RUN ในรุ่นนี้; static MSI และ dormant connector state ไม่ได้แปลว่า MCP หรือ provider พร้อมใช้งานจริง

ถ้า permission หรือ connector schema เปลี่ยน ให้ refresh/recreate custom app ใน ChatGPT และเริ่ม conversation ใหม่เพื่อให้ schema ที่เห็นตรงกับ runtime ปัจจุบัน

## Credits & licence

ComGu พัฒนาต่อยอดจากโค้ดของโครงการ **Chat On Steroids** และคงสิทธิ์ตาม MIT License เดิม ขอบคุณผู้สร้างและผู้มีส่วนร่วมของ upstream ที่วางฐานระบบ MCP/desktop bridge ไว้

MIT — ดู [`LICENSE`](LICENSE)

ComGu ไม่ได้เป็นผลิตภัณฑ์ของ OpenAI และไม่ได้รับการรับรองจาก OpenAI คำว่า ChatGPT ใช้เพื่ออธิบายระบบที่โปรเจกต์นี้เชื่อมต่อด้วยเท่านั้น
