<div align="center">
  <img src="artwork/comgu-logo.jpg" width="96" alt="ComGu logo" />
  <h1>ComGu</h1>
  <p><strong>ให้ ChatGPT ทำงานกับเครื่องของเราได้จริง โดยยังคุมสิทธิ์และขอบเขตไว้ที่เครื่องเรา</strong></p>
  <p>Files · Terminal · Multi-machine CLI · Desktop control</p>
  <p>
    <a href="#download"><strong>Download</strong></a>
    · <a href="#quick-start">Quick start</a>
    · <a href="#gemini-windows">Gemini (Windows)</a>
    · <a href="#security-model">Security</a>
    · <a href="#build-from-source">Build</a>
  </p>
</div>

## ComGu คืออะไร

ComGu คือ desktop bridge ที่เราใช้ให้ ChatGPT เชื่อมกับเครื่องพัฒนาแบบควบคุมได้ผ่าน MCP โดยตัวแอปเป็นคนถือสิทธิ์จริงทั้งหมด ไม่ใช่เว็บ ChatGPT เอง

ตัวแอปจัดการโฟลเดอร์ที่อนุญาต สิทธิ์ การเชื่อมต่อ และ terminal โดยตรงผ่าน MCP ไม่ต้องลงส่วนขยาย Chrome และเชื่อม Gemini แยกได้บน Windows

โปรเจกต์ยังเป็น beta สำหรับใช้งานในกลุ่ม ให้ตรวจสิทธิ์และขอบเขตทุกครั้งก่อนเชื่อมกับเครื่อง

## Download

**Stable: [ComGu 4.1.3](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.3)** เลือกไฟล์ให้ตรงระบบและสถาปัตยกรรม ตารางนี้ลิงก์ไปยังรุ่นที่ระบุในแต่ละช่อง

| Platform | x64 | ARM64 |
| --- | --- | --- |
| **Windows** | [EXE](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-Setup-x64.exe) | [EXE · 4.1.2](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.2/ComGu-Setup-arm64.exe) |
| **macOS** | — | [DMG](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-macOS-arm64.dmg) · [ZIP](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-macOS-arm64.zip) (Apple silicon) |
| **Linux** | [AppImage](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-Linux-x64.AppImage) · [DEB](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-Linux-x64.deb) | [AppImage](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-Linux-arm64.AppImage) · [DEB](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-Linux-arm64.deb) |

**Windows ARM64:** รุ่น 4.1.3 ไม่มีทั้งตัวติดตั้ง Desktop และ CLI สำหรับ Windows ARM64 ให้ใช้ [4.1.2](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.2) ในตาราง ไม่ต้องใช้ตัวติดตั้ง x64 แทน

### ComGu CLI

CLI ใช้กับ Windows และ Linux โดยไม่ต้องเปิด Desktop UI และใช้กฎการเป็นเจ้าของโปรไฟล์ชุดเดียวกับ Desktop เพื่อไม่ให้สองโปรแกรมเขียนโปรไฟล์เดียวกันพร้อมกัน

| CLI | x64 | ARM64 |
| --- | --- | --- |
| **Windows** | [ZIP](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-CLI-windows-x64.zip) | [ZIP · 4.1.2](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.2/ComGu-CLI-windows-arm64.zip) |
| **Linux** | [TAR.GZ](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-CLI-linux-x64.tar.gz) | [TAR.GZ](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/ComGu-CLI-linux-arm64.tar.gz) |

CLI ต้องใช้ **Node.js 22 ขึ้นไป** ใช้ `comgu --version` ตรวจรุ่น, `comgu setup` ตั้งค่าโปรไฟล์ครั้งแรก และ `comgu status` ตรวจว่าโปรแกรมไหนกำลังใช้โปรไฟล์อยู่

ทางเลือก: [สคริปต์ Linux](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/install.sh) หรือ [สคริปต์ Windows PowerShell (x64)](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/install.ps1). สคริปต์เลือก Stable ล่าสุดถ้าไม่ได้ระบุ `COMGU_VERSION` สำหรับ Windows ARM64 ให้ใช้ ZIP 4.1.2 จากตาราง ส่วน npm เป็นช่องทางแยกและไม่ได้เผยแพร่ 4.1.3 ในรอบนี้

ตรวจ SHA-256 จากรุ่นเดียวกับไฟล์ที่ดาวน์โหลด: [4.1.3](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.3/SHA256SUMS.txt) · [4.1.2 (Windows ARM64)](https://github.com/Tanaboonnnnn/Com-gu/releases/download/v4.1.2/SHA256SUMS.txt)

> แอป Desktop ยังไม่มีลายเซ็นจากผู้เผยแพร่ และ macOS ยังไม่ผ่าน notarization จึงอาจมีคำเตือนจาก Windows SmartScreen หรือ macOS Gatekeeper

- **macOS (Apple silicon):** ต้องใช้ macOS 12 Monterey or newer
- **Linux:** ถ้าระบบปิด **unprivileged user namespaces** ตัวเปิด AppImage อาจใช้ `--no-sandbox` โดยอัตโนมัติ ซึ่งปิด Chromium sandbox บน Debian/Ubuntu ที่มีข้อจำกัดนี้ ให้เลือก DEB แทน อย่าปิด sandbox เอง

## จุดเด่นของเวอร์ชันนี้

- **ComGu Core** อ่าน ค้น และแก้ไฟล์ในโฟลเดอร์ที่อนุญาต รวมถึงใช้ terminal ผ่าน `exec_command` และ `write_stdin`
- **โฟลเดอร์สำหรับ GPT และ Gemini** ตั้งสิทธิ์แยกกัน หรือใช้โฟลเดอร์เดียวกันผ่านสวิตช์ **ใช้ทั้งคู่** ใน Windows
- **Activity → Device actions** แสดงการเริ่มและจบคำสั่งที่แอปสังเกตได้ บางรายการมีตัวอย่างชื่อคำสั่งที่ผ่านการคัดกรอง แต่ไม่มีอาร์กิวเมนต์ดิบ ข้อความเอาต์พุต หรือข้อมูลลับ และไม่ใช่ประวัติถาวรทั้งเครื่อง
- **Desktop control** ใช้ได้บน Windows และ Linux เฉพาะเมื่อระบบยืนยันความสามารถที่ต้องใช้ได้ ส่วน macOS ใช้ Core เท่านั้น
- **CLI แยกจาก Desktop** สำหรับ Windows และ Linux ตัวแอป Desktop รองรับทั้งภาษาไทยและอังกฤษ

## Quick start

ถ้าจะเชื่อม **Gemini** ให้เริ่มที่ [Gemini (Windows)](#gemini-windows) ได้เลย ไม่ต้องสร้าง OpenAI Tunnel หรือกรอกคีย์ของ ChatGPT ก่อน

### ChatGPT

1. ดาวน์โหลด build ให้ตรง OS/CPU แล้วเปิด **ComGu**
2. เพิ่มโฟลเดอร์ที่ต้องการในหน้า Home แล้วเปิดสิทธิ์เท่าที่ใช้ ถ้ามีหลายโฟลเดอร์ ให้ระบุชื่อโฟลเดอร์เมื่อขอให้ ChatGPT ทำงาน
3. ตั้งค่า OpenAI Secure MCP Tunnel หรือ HTTPS tunnel ที่ต้องการ
4. ใน ChatGPT เปิด Developer mode แล้วเพิ่ม **ComGu Core**; เพิ่ม **ComGu Desktop** เมื่อ host/runtime รายงาน Desktop capability ที่ใช้งานได้
5. ลองอ่านไฟล์ในโฟลเดอร์ที่เปิดสิทธิ์ไว้ แล้วตรวจในหน้า Setup ว่า connector ได้รับคำขอแล้ว

### Gemini (Windows)

เริ่มจาก **หน้าหลัก → โฟลเดอร์** อนุญาตโฟลเดอร์ทดสอบที่มีไฟล์ `hello.txt` และไม่ใส่ข้อมูลลับ เริ่มด้วยสิทธิ์อ่าน/ค้นก่อน แล้วไปที่ **Setup → Connect Gemini** ไม่ต้องตั้งค่า ChatGPT หรือต่อ OpenAI Tunnel ก่อน

- **Tailscale:** กด **Check Tailscale** เพื่อดูสถานะและสาเหตุที่ติด หากจะย้ายจากที่อยู่เดิมที่กำลังเชื่อมอยู่ ให้ **Quit** จากไอคอน ComGu แล้วเปิดใหม่ ไม่ต้องกด Disconnect จากนั้นเลือก **Use standard URL (443)** และ **Connect Gemini** ที่อยู่ Funnel สาธารณะจะลงท้ายด้วย `/comgu/mcp` โดยไม่ต้องเปิด Terminal เอง ถ้าใช้ HTTPS ร่วมกับแอปอื่นอยู่ ให้ยืนยันเฉพาะเมื่อคุณคุมพาธที่จะสงวนและเชื่อถือทุกแอปที่ใช้ต้นทางเดียวกัน การยกเลิกไม่เปลี่ยนค่าที่บันทึกหรือคู่เดิม
- **zrok v2 (ทางเลือก):** ใน Setup เปิด **Use an existing zrok v2 address** สำหรับ Reserved Name สาธารณะเฉพาะของคุณที่ลงท้ายด้วย `.shares.zrok.io` ต้องมี share ที่ชี้มายัง ComGu อยู่แล้ว จากนั้นเลือก **Verify public link and connect** และยืนยันตามขอบเขตที่แอปแสดง ComGu ไม่สร้าง share ให้และไม่เปลี่ยน Tailscale หากเจอหน้าคำเตือนหรือหน้าเข้าสู่ระบบ การเชื่อมต่อจะหยุด

นำ MCP URL, Client ID และ Client Secret ของการเชื่อมต่อนี้ไปใส่ใน [Gemini บนเว็บ](https://gemini.google.com/apps) ส่วน Pairing code ใช้เฉพาะที่หน้าอนุญาตของ ComGu ไม่ใส่ค่าเหล่านี้ในแชต ถ้าเปลี่ยนที่อยู่ต้องจับคู่ใหม่ เมื่ออนุญาตแล้วให้ลองอ่าน `hello.txt` จริง สถานะเส้นทางที่ตรวจผ่านในเครื่องอย่างเดียวไม่ใช่หลักฐานว่า Gemini อ่านได้

ดู [วิธีตั้งค่าและแก้ปัญหา Gemini](https://github.com/Tanaboonnnnn/Com-gu/blob/v4.1.3/extras/gemini-preview/README.md#connect-gemini-to-an-approved-windows-workspace) และ [เงื่อนไขของ Google](https://support.google.com/gemini/answer/17209137?hl=en) หากไม่พบ Custom apps

**ผลทดสอบของ 4.1.3:** [CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/49892630133) ใช้ตัวติดตั้ง Windows x64 ที่เผยแพร่จริงเพื่อทดสอบการติดตั้ง อัปเกรดจาก 3.3.12/4.1.2 และย้อนกลับ การทดสอบ OAuth ใช้ข้อมูลจำลองใน CI ยังไม่ยืนยัน Funnel จริง, zrok ที่โฮสต์จริง, Gemini Web ที่ที่อยู่ของคุณ, การกดยินยอมด้วยมือ หรือปุ่ม Update ในแอป ดู [รายละเอียดและข้อจำกัดใน release notes](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.3)

## MCP surfaces

| Connector | ใช้ทำอะไร | Tools |
| --- | --- | --- |
| **ComGu Core** | files, search, patch, terminal | `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin` |
| **ComGu Desktop** | capability-gated desktop observation/control | `observe`, `computer` |
| **Gemini (Windows)** | เลือกทีละโฟลเดอร์จากชุดที่อนุญาต แยกสิทธิ์อ่าน/แก้ไข ไม่มี shell, รูปภาพ หรือ Desktop | `read`, `find`, `files_patch_v1` |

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

ดู [นโยบายความปลอดภัยของ 4.1.3](https://github.com/Tanaboonnnnn/Com-gu/blob/v4.1.3/SECURITY.md) และ [วิธีแจ้งปัญหาส่วนตัว](SECURITY.md#reporting-a-vulnerability)

## Development

README นี้อธิบายรุ่นที่เผยแพร่ ซอร์สบน `main` อาจเป็นคนละรุ่น หากต้องการรันหรือ build 4.1.3 ให้ใช้ tag นี้

```sh
git clone --branch v4.1.3 --depth 1 https://github.com/Tanaboonnnnn/Com-gu.git
cd Com-gu
npm ci
npm run dev
npm run typecheck
npm test
```

## Build from source

ใช้ Node.js 22 ขึ้นไปและ OS/CPU ตรงกับแพ็กเกจที่จะ build สำหรับ Windows ต้องใช้ Go 1.27.5 ตามที่รุ่นนี้กำหนด รายการด้านล่างคือเป้าหมายของ Desktop ที่เผยแพร่ใน 4.1.3

```sh
# Windows x64
npm run dist:x64

# macOS (Apple silicon)
npm run dist:mac:arm64

# Linux
npm run dist:linux:x64
npm run dist:linux:arm64
```

ผลลัพธ์อยู่ใน `release/` ดู [เกณฑ์เช็กลิงก์และข้อมูลก่อนปิดงานรีลีส](CONTRIBUTING.md#release-readme-checklist)

## Project status

ติดตามรุ่นใหม่ที่ [GitHub Releases](https://github.com/Tanaboonnnnn/Com-gu/releases/latest)

ถ้า permission หรือ connector schema เปลี่ยน ให้ refresh/recreate custom app ใน ChatGPT และเริ่ม conversation ใหม่เพื่อให้ schema ที่เห็นตรงกับ runtime ปัจจุบัน

## Credits & licence

ComGu พัฒนาต่อยอดจากโค้ดของโครงการ **Chat On Steroids** และคงสิทธิ์ตาม MIT License เดิม ขอบคุณผู้สร้างและผู้มีส่วนร่วมของ upstream ที่วางฐานระบบ MCP/desktop bridge ไว้

MIT — ดู [`LICENSE`](LICENSE)

ComGu ไม่ได้เป็นผลิตภัณฑ์ของ OpenAI และไม่ได้รับการรับรองจาก OpenAI คำว่า ChatGPT ใช้เพื่ออธิบายระบบที่โปรเจกต์นี้เชื่อมต่อด้วยเท่านั้น
