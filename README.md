<div align="center">
  <img src="artwork/comgu-logo.jpg" width="96" alt="ComGu logo" />
  <h1>ComGu</h1>
  <p><strong>ให้ ChatGPT ทำงานกับเครื่องของเราได้จริง โดยยังคุมสิทธิ์และขอบเขตไว้ที่เครื่องเรา</strong></p>
  <p>Files · Terminal · Multi-machine CLI · Desktop control</p>
  <p>
    <a href="../../releases/latest"><strong>Download</strong></a>
    · <a href="#quick-start">Quick start</a>
    · <a href="#gemini-windows-linux">Gemini (Windows, Linux)</a>
    · <a href="#security-model">Security</a>
    · <a href="#build-from-source">Build</a>
  </p>
</div>

## ComGu คืออะไร

ComGu คือ desktop bridge ที่เราใช้ให้ ChatGPT เชื่อมกับเครื่องพัฒนาแบบควบคุมได้ผ่าน MCP โดยตัวแอปเป็นคนถือสิทธิ์จริงทั้งหมด ไม่ใช่เว็บ ChatGPT เอง

ตัวแอปจัดการโฟลเดอร์ที่อนุญาต สิทธิ์ การเชื่อมต่อ และ terminal โดยตรงผ่าน MCP ไม่ต้องเปิด Chrome หรือจับคู่ส่วนขยาย

โปรเจกต์นี้ทำไว้เพื่อใช้งานจริงในกลุ่มของเราเองก่อน จึงเน้นความสามารถ ความโปร่งใสของ permission และการ recover งานยาว มากกว่าความเป็นผลิตภัณฑ์ commercial ที่ polish ทุกจุด

## Download

หน้านี้ลิงก์ไปยัง ComGu รุ่นล่าสุดที่เผยแพร่แล้ว โดย GitHub release workflow จะสร้าง native packages บน runner ของแต่ละ OS/CPU ก่อนเผยแพร่

| Platform | x64 | ARM64 |
| --- | --- | --- |
| **Windows** | [EXE](../../releases/latest/download/ComGu-Setup-x64.exe) | [EXE](../../releases/latest/download/ComGu-Setup-arm64.exe) |
| **macOS** | — | [DMG](../../releases/latest/download/ComGu-macOS-arm64.dmg) · [ZIP](../../releases/latest/download/ComGu-macOS-arm64.zip) |
| **Linux** | [AppImage](../../releases/latest/download/ComGu-Linux-x64.AppImage) · [DEB](../../releases/latest/download/ComGu-Linux-x64.deb) | [AppImage](../../releases/latest/download/ComGu-Linux-arm64.AppImage) · [DEB](../../releases/latest/download/ComGu-Linux-arm64.deb) |

### ComGu CLI

CLI เป็น standalone runtime/admin client สำหรับ Windows และ Linux เหมาะกับเครื่อง server/VM ที่ไม่ต้องการเปิด Desktop UI และใช้ profile ownership/control channel ชุดเดียวกับ Desktop เพื่อป้องกันการมี runtime สองตัวเขียน profile เดียวกันพร้อมกัน

สำหรับรุ่น 4.0.0 ให้ดาวน์โหลดไฟล์ CLI จาก GitHub Release ตามระบบและสถาปัตยกรรมด้านล่าง แล้วตรวจ SHA-256 ก่อนใช้ ส่วนคำสั่งนี้จะติดตั้งรุ่นล่าสุดที่เผยแพร่ผ่าน npm ซึ่งอาจยังเป็นรุ่นก่อนหน้า:

```sh
npm install -g comgu-cli
```

Linux แบบไม่ต้องใช้ npm package installer:

```sh
curl -fsSL https://github.com/Tanaboonnnnn/Com-gu/releases/latest/download/install.sh | sh
```

Headless Linux setup is self-contained in v3.3.1: run `comgu setup --name <machine-name>` and then `comgu doctor`. When no stronger credential source is available, setup creates a validated user-private `0600` profile key automatically; no manual `COMGU_CREDENTIAL_KEY` export is required.


Windows PowerShell:

```powershell
irm https://github.com/Tanaboonnnnn/Com-gu/releases/latest/download/install.ps1 | iex
```

ทั้ง npm, shell และ PowerShell ใช้ CLI artifact ชุดเดียวกับที่ GitHub Release workflow build/smoke และตรวจ SHA-256 แล้ว ไม่ได้มี CLI implementation แยกกัน. ใช้ `comgu update` เพื่ออัปเดตตาม channel ที่ติดตั้ง และ `comgu uninstall` สำหรับ one-line installs; npm-managed install ใช้ `npm uninstall -g comgu-cli`.

| CLI | x64 | ARM64 |
| --- | --- | --- |
| **Windows** | [ZIP](../../releases/latest/download/ComGu-CLI-windows-x64.zip) | [ZIP](../../releases/latest/download/ComGu-CLI-windows-arm64.zip) |
| **Linux** | [TAR.GZ](../../releases/latest/download/ComGu-CLI-linux-x64.tar.gz) | [TAR.GZ](../../releases/latest/download/ComGu-CLI-linux-arm64.tar.gz) |

CLI ต้องใช้ **Node.js 22+**. ใช้ `comgu --version` ตรวจรุ่น, `comgu setup` สำหรับตั้งค่า profile ครั้งแรก และ `comgu status` เพื่อตรวจ runtime ที่กำลังถือ profile อยู่. หากเครื่องดับระหว่าง stale-owner recovery จน `.comgu-control.recovery` ค้าง ให้ใช้ `comgu doctor --repair-ownership` ซึ่งจะลบ marker เฉพาะเมื่อยืนยันแล้วว่า endpoint, owner และ recovery contender ไม่ได้มีชีวิตอยู่. Direct ZIP/TAR.GZ ด้านล่างยังคงไว้เป็น manual fallback.

ตรวจ hash ของไฟล์ที่ดาวน์โหลดได้จาก `SHA256SUMS.txt` ใน release เดียวกัน

> Release binaries ตอนนี้ยัง **unsigned** และ macOS ยัง **unnotarized** ดังนั้น Windows SmartScreen / macOS Gatekeeper อาจเตือน นี่เป็น build สำหรับใช้งานในกลุ่ม ไม่ใช่ signed commercial distribution

macOS builds ต้องใช้ **macOS 12 Monterey or newer**. สำหรับ Linux, AppImage ใช้ static launcher ของ electron-builder; ถ้าเครื่องปิด **unprivileged user namespaces** launcher อาจ fallback ไปเปิด Chromium ด้วย `--no-sandbox` ดังนั้นบน Debian/Ubuntu ที่จำกัด sandbox แนะนำใช้ DEB แทน

## จุดเด่นของเวอร์ชันนี้

- **English / ไทย** สลับภาษาได้ในตัวแอป
- **Core tools** อ่าน ค้นหา และแก้ไฟล์ในโฟลเดอร์ที่อนุญาต ใช้ terminal ต่อเนื่องผ่าน `exec_command` และ `write_stdin` — ทั้งฝั่ง ChatGPT และ Gemini ใช้ชุดเครื่องมือเดียวกัน (รวม `view_image`, `apply_patch`, `files_patch_v1`, งานโปรเจกต์ `run_project_task`/`job_status`/`job_logs`/`cancel_job` และ `observe`/`computer`)
- **Standalone multi-machine CLI** สำหรับ Windows/Linux พร้อม profile ownership ร่วมกับ Desktop, machine identity ที่เสถียร และ admin control channel
- **Enabled folder allowlist** ใช้สวิตช์ ON/OFF ที่หน้า Home กำหนดสิทธิ์ file tools โดยตรง ไม่ต้องผูก workspace กับแต่ละแชต
- **Windows Run command sandbox** ใช้ MXC ProcessContainer จำกัด process tree ให้อยู่ใน WorkspaceScope; ถ้ายืนยัน confinement ไม่ได้ ระบบจะปิด Run-scoped commands แบบ fail closed แทนการรัน unrestricted
- **System Health** แยกสถานะ Desktop, MCP Core และ Tunnel
- **Desktop automation แบบ capability-gated** — Windows รองรับ screen/windows/input/clipboard เต็มชุด; Linux มี X11 และ Wayland adapter ที่ fail closed เมื่อยังพิสูจน์ capture/coordinate authority ไม่ได้

## Quick start

ถ้าจะเชื่อม **Gemini** ให้เริ่มที่ [Gemini (Windows, Linux)](#gemini-windows-linux) ได้เลย ไม่ต้องสร้าง OpenAI Tunnel หรือกรอกคีย์ของ ChatGPT ก่อน

### ChatGPT

1. ดาวน์โหลด build ให้ตรง OS/CPU แล้วเปิด **ComGu**
2. ตรวจ permission ในหน้า Home, เพิ่ม project folders ที่ต้องการ แล้วเปิด/ปิดสิทธิ์แต่ละโฟลเดอร์ด้วยสวิตช์ ON/OFF; แชทไม่ต้องเลือก workspace ซ้ำ
3. ตั้งค่า OpenAI Secure MCP Tunnel หรือ HTTPS tunnel ที่ต้องการ
4. ใน ChatGPT เปิด Developer mode แล้วเพิ่ม **ComGu Core**; เพิ่ม **ComGu Desktop** เมื่อ host/runtime รายงาน Desktop capability ที่ใช้งานได้
5. ลองอ่านไฟล์ในโฟลเดอร์ที่เปิดสิทธิ์ไว้ แล้วตรวจในหน้า Setup ว่า connector ได้รับคำขอแล้ว

### Gemini (Windows, Linux)

เริ่มที่ **หน้าหลัก → โฟลเดอร์** แล้วไปที่ **ตั้งค่า → เชื่อม Gemini** ใน ComGu บน Windows หรือ Linux (Ubuntu) บน Linux ต้องมี Tailscale CLI (`tailscale`) และเปิด daemon ไว้ — ComGu ใช้ LocalAPI ผ่าน Unix socket ของ daemon โดยตรง ถ้ารุ่นที่ติดตั้งไม่มีแบบฟอร์มตรวจ Tailscale ให้ดู[คู่มือโปรไฟล์เก่าและวิธีเชื่อม](extras/gemini-preview/README.md#connect-gemini-to-an-approved-windows-workspace) ไม่ต้องคัดลอกข้อมูลจากเครื่องอื่น

1. สร้างโฟลเดอร์ทดลองเล็ก ๆ ใส่ไฟล์ `hello.txt` หนึ่งบรรทัดที่ไม่เป็นความลับ กด **+ Gemini** เพื่อเพิ่มโฟลเดอร์นี้แบบอ่าน/ค้น หรือกด **ใช้ทั้งคู่** ในแถวโฟลเดอร์ GPT ที่มีอยู่แล้ว อย่าเพิ่งเปิด **ให้ Gemini แก้ไฟล์** — สิทธิ์ Shell/แก้ไฟล์/หน้าจอเป็นสิทธิ์ระดับเครื่องที่ใช้ร่วมกับ ChatGPT (Gemini ใช้เครื่องมือชุดเดียวกับ Core + Desktop)
2. **ถ้าเคยใช้ :8443 หรือ :10000** และต้องการ URL มาตรฐาน ให้กด **ใช้ URL มาตรฐาน (443)** ใน Setup ถ้าเชื่อมอยู่ให้เลือก Quit จากไอคอน ComGu แล้วเปิดใหม่ ไม่ต้องกด Disconnect หรือยกเลิกคู่เดิม ถ้าเพิ่งติดตั้ง ให้เลือกโฟลเดอร์ เว้นช่อง HTTPS ว่าง กด **ตรวจ Tailscale** แล้ว **บันทึกในเครื่อง** การบันทึกยังไม่เปิดเส้นทางสาธารณะ
   - หาก 443 มีแอปสาธารณะที่ `/` อยู่แล้วและตรวจผ่าน ให้กด **เชื่อม Gemini** เพื่อพิจารณาสงวนพาธแทนการบันทึกก่อน ยืนยันเฉพาะเมื่อคุณดูแลและเชื่อถือทุกแอปบน HTTPS เดียวกัน และพาธใหม่ยังไม่ถูกใช้งาน เมื่อยกเลิก ค่าที่บันทึกไว้และคู่เดิมไม่เปลี่ยน
3. กด **เชื่อม Gemini** ตรวจโฟลเดอร์ สิทธิ์ และปลายทางในหน้าต่างยืนยันของ ComGu ถ้ายินยอมให้เปิด [Funnel สาธารณะ](https://tailscale.com/docs/features/tailscale-funnel) จึงกด **Allow Gemini** URL มาตรฐานลงท้ายด้วย `/comgu/mcp` ไม่มีเลขพอร์ต ไม่ต้องเปิดเทอร์มินัล ไม่ทับเส้นทางของแอปอื่น เปิด ComGu ไว้ตลอดการใช้งาน เมื่อเปลี่ยนจาก URL เดิม ให้ใช้ข้อมูลจับคู่ชุดใหม่ทั้งชุด
4. ใน [Gemini บนเว็บ](https://gemini.google.com/apps) เลือก **Connected Apps → Custom apps** ใส่ **MCP URL** ของ ComGu แล้วเปิด **Advanced features → Show more** เพื่อใส่ **Client ID** กับ **Client Secret** ส่วน **Pairing code** ใช้ครั้งเดียวภายใน 5 นาทีที่หน้าอนุญาตของ ComGu เท่านั้น ห้ามใส่ค่าเหล่านี้ในแชต ถ้าใช้คู่เดิมได้ ไม่ต้องลงทะเบียนใหม่ เส้นทางหนึ่งเชื่อมได้สูงสุด **8 บัญชี Gemini** พร้อมกัน — กด **เพิ่มบัญชี Gemini** เพื่อสร้าง Client ID, Client Secret และ Pairing code ชุดใหม่สำหรับบัญชีถัดไป โดยบัญชีเดิมไม่ถูกตัดออก
5. พิมพ์ `@` เลือกแอป ComGu แล้วขอให้อ่าน `hello.txt` โดยไม่เฉลยเนื้อหา เทียบคำตอบกับไฟล์จริงและดู **Activity** ว่าคำขอ `read` สำเร็จ การมี URL หรือเห็นแค่รายการเครื่องมือยังไม่พอ
6. เมื่ออ่านไฟล์แรกผ่านแล้ว ค่อยเปิดโฟลเดอร์เพิ่มเติมทีละอันและยืนยันขอบเขตใหม่ ระบุชื่อโฟลเดอร์ทุกครั้งเมื่อมีหลายโฟลเดอร์ การแก้ไฟล์ต้องอนุญาตเพิ่ม หยุดใช้ด้วย **Disconnect Gemini** (ตัดทุกบัญชีของเส้นทางนั้น) และยกเลิกการเชื่อมใน Gemini ด้วย ไม่ใช่แค่ซ่อนข้อมูลจับคู่

หากไม่พบ Custom apps ให้ตรวจ[เงื่อนไขของ Google](https://support.google.com/gemini/answer/17209137?hl=en) ก่อนเปลี่ยนการตั้งค่าเครื่อง ดู[วิธีแยกปัญหาที่ HTTPS, OAuth และการอ่านไฟล์](extras/gemini-preview/README.md#check-which-step-was-reached) และ[เกณฑ์ทดสอบรุ่นรวม](docs/gemini-windows-acceptance.md)

## MCP surfaces

| Connector | ใช้ทำอะไร | Tools |
| --- | --- | --- |
| **ComGu Core** | files, search, patch, terminal, project jobs | `read`, `view_image`, `find`, `apply_patch`, `files_patch_v1`, `exec_command`, `write_stdin`, `run_project_task`, `job_status`, `job_logs`, `cancel_job` (+ `session`, `agents` เมื่อเปิดใช้) |
| **ComGu Desktop** | capability-gated desktop observation/control | `observe`, `computer` |
| **Gemini (Windows, Linux)** | MCP เดียว ใช้ชุดเครื่องมือเดียวกับ Core + Desktop | `read`, `view_image`, `find`, `apply_patch`, `files_patch_v1`, `exec_command`, `write_stdin`, `run_project_task`, `job_status`, `job_logs`, `cancel_job`, `observe`, `computer` |

บน Linux (Ubuntu) Gemini ใช้ connector เดียวกับ Windows: ตรวจเส้นทางด้วย `tailscale` CLI, จองพาธ `/comgu` ผ่าน Tailscale LocalAPI บน Unix socket (`/run/tailscale/tailscaled.sock` หรือกำหนดเองด้วย `COMGU_TAILSCALE_SOCKET`), รองรับ zrok v2 และรันงานโปรเจกต์ด้วย Node/npm ของระบบ; `observe`/`computer` ใช้สิทธิ์ Desktop ของ Linux (X11/Wayland) ที่เปิดใน Settings

`ComGu Desktop` พร้อมใช้งานบน Windows และบน Linux graphical sessions ที่ adapter พิสูจน์ capability ได้จริง. Wayland จะยอมให้ coordinate pointer action เฉพาะเมื่อมี authoritative frame เดียวกับ input stream; ถ้าพิสูจน์ไม่ได้จะ fail closed. macOS ใช้ Core เท่านั้นในรุ่นนี้

## อัปเกรดจากรุ่นที่มีส่วนขยาย

รุ่นนี้ไม่มี Chrome companion, ประวัติแชตใหม่, worker tabs, Compact & Resume หรือ Goal loop และไม่ส่งคำขอไปยัง OpenRouter หากเคยติดตั้งส่วนขยายแบบ Load unpacked ให้ปิดหรือลบส่วนขยายเดิมจากหน้า Extensions ของเบราว์เซอร์เอง แอปจะไม่แก้โปรไฟล์เบราว์เซอร์ ไม่ลบไฟล์ประวัติ และไม่ลบคีย์เดิมอัตโนมัติ

รีเฟรชรายการเครื่องมือของ ComGu ใน ChatGPT แล้วเปิดแชตใหม่ หากยังเห็น `session` หรือ `agents` ให้ตรวจว่าเชื่อมกับเวอร์ชันที่ถูกต้อง ไม่ต้องสร้าง API key หรือ tunnel ใหม่เพียงเพราะปิดส่วนขยาย

## Security model

ComGu ไม่ใช่ VM เต็มรูปแบบ สิทธิ์พื้นฐานยังเป็นสิทธิ์ของ user account ที่รันโปรแกรม แต่ใน active Run ระบบใช้ WorkspaceScope เป็น authority ของ file tools และใช้ OS process sandbox สำหรับ Run-scoped commands บน Windows

- File tools เข้าถึงได้เฉพาะโฟลเดอร์ที่อนุญาตให้ connector นั้นและผ่านการตรวจ canonical path การปิดโฟลเดอร์ของ GPT ไม่ได้ปิดสิทธิ์ Gemini ที่อนุญาตแยกไว้ (และกลับกัน)
- ใน active Run บน Windows, terminal process และ descendants ถูกจำกัดด้วย MXC ProcessContainer ให้อยู่ใน effective WorkspaceScope ถ้า backend/host preparation ยังยืนยันไม่ได้ Run-scoped command จะ fail closed
- **คำสั่ง shell ปกติของ ChatGPT ใช้สิทธิ์บัญชีที่รัน ComGu** จึงเข้าถึงไฟล์นอกโฟลเดอร์ที่อนุญาตได้ แม้หน้า Setup จะแสดงว่า Sandbox พร้อมใช้งาน ระบบปฏิบัติการจำกัดขอบเขต WorkspaceScope เฉพาะคำสั่งที่ผูกกับ Run เท่านั้น
- Desktop control เป็นสิทธิ์ระดับ desktop/session และไม่ได้ถูกจำกัดด้วย project folder; capability ที่ expose ขึ้นกับ host adapter และ permission ปัจจุบัน
- MCP server รับการเชื่อมต่อบน loopback ส่วนการเข้าถึงจากภายนอกผ่าน tunnel ที่ตั้งค่าไว้เท่านั้น
- ข้อมูลลับที่จัดเก็บด้วย Electron ใช้ `safeStorage` / OS credential backend ส่วนข้อมูลจับคู่ Gemini เก็บแยกจากไฟล์ตั้งค่าในโปรไฟล์ของเครื่อง อย่าแชร์โฟลเดอร์โปรไฟล์
- Read-only mode เป็น kill switch สำหรับ mutation หลัก เช่น file write, command execution และ desktop input

อย่า approve ทั้ง drive หรือ home/profile ทั้งก้อนถ้าไม่จำเป็น และควรใช้กับงานที่มี backup หรือ version control

Windows บางเครื่องที่ MXC ใช้ AppContainer+DACL fallback ต้องทำ one-time **Prepare Windows host** ผ่านปุ่มใน ComGu และ UAC ก่อนเปิด Run-scoped commands การกดปุ่มนี้ไม่ได้จำกัดสิทธิ์ของ shell ปกติ ขั้นตอนนี้ต้องให้ผู้ใช้อนุมัติเอง การ build, test และเปิดแอปจะไม่ยกระดับสิทธิ์หรือเตรียม host ให้อัตโนมัติ

รายละเอียดเพิ่มอยู่ใน [`SECURITY.md`](SECURITY.md)

## Development

```sh
npm ci
npm run dev
npm run typecheck
npm test
```

## Build from source

Packaging ควรรันบน OS เป้าหมายจริง โดย release workflow ของ repo จะแยก native runners ต่อ platform/architecture

```sh
# Windows
npm run dist:x64
npm run dist:arm64

# macOS (Apple silicon; Intel is not included in official release CI)
npm run dist:mac:arm64

# Linux
npm run dist:linux:x64
npm run dist:linux:arm64
```

Outputs อยู่ใน `release/`

## Project status

ComGu ยังเป็น beta สำหรับใช้งานในกลุ่ม ลิงก์ดาวน์โหลดข้างต้นชี้ไปยังรุ่นที่เผยแพร่ล่าสุด ซึ่งอาจต่างจากซอร์สในสาขานี้

ถ้า permission หรือ connector schema เปลี่ยน ให้ refresh/recreate custom app ใน ChatGPT และเริ่ม conversation ใหม่เพื่อให้ schema ที่เห็นตรงกับ runtime ปัจจุบัน

## Credits & licence

ComGu พัฒนาต่อยอดจากโค้ดของโครงการ **Chat On Steroids** และคงสิทธิ์ตาม MIT License เดิม ขอบคุณผู้สร้างและผู้มีส่วนร่วมของ upstream ที่วางฐานระบบ MCP/desktop bridge ไว้

MIT — ดู [`LICENSE`](LICENSE)

ComGu ไม่ได้เป็นผลิตภัณฑ์ของ OpenAI และไม่ได้รับการรับรองจาก OpenAI คำว่า ChatGPT ใช้เพื่ออธิบายระบบที่โปรเจกต์นี้เชื่อมต่อด้วยเท่านั้น
