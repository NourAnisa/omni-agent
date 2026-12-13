<div align="center">

<img src="assets/logo.png" alt="Omni Agent Logo" width="380" />

# Omni Agent

### **Unified Rust Autonomous AI Agent — Ringan, Cepat, Lokal-Pertama, & Serba Bisa**

Menggabungkan kekuatan terbaik dari **omp.sh**, **Antigravity**, **OpenHands**, **Hermes Agent**, dan **OpenClaw** ke dalam satu aplikasi desktop native **Rust** (~25 MB RAM) yang ramah pemula.

[![Release](https://img.shields.io/github/v/release/NourAnisa/omni-agent?style=for-the-badge&color=ea580c)](https://github.com/NourAnisa/omni-agent/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-Native_WebView2-0f172a?style=for-the-badge&logo=rust)](https://www.rust-lang.org/)
[![RAM](https://img.shields.io/badge/RAM-~25_MB-16a34a?style=for-the-badge)](#perbandingan-ringan--cepat)
[![License](https://img.shields.io/badge/License-MIT-2563eb?style=for-the-badge)](LICENSE)

[Quick Start 30 Detik](#-quick-start-30-detik) · [Fitur Unggulan](#-fitur-unggulan) · [Perbandingan Ringan](#-perbandingan-ringan--cepat) · [Keamanan](#%EF%B8%8F-keamanan-hardened) · [Build dari Source](#%EF%B8%8F-build-dari-source)

</div>

---

## ⚡ Quick Start (30 Detik)

### 🪟 Windows 10 / 11 (64-bit)

**Cara 1 — 1-Baris PowerShell (Paling Cepat & 100% Bebas Blokir Chrome/Thorium):**
Buka **PowerShell**, lalu tempel perintah berikut:
```powershell
irm https://raw.githubusercontent.com/NourAnisa/omni-agent/main/install.ps1 | iex
```
*(Otomatis mengunduh rilis terbaru, memverifikasi integritas **SHA-256**, dan membuka wizard installasi Next → Install → Finish lengkap dengan shortcut Desktop, Start Menu, & opsi Run as Administrator.)*

**Cara 2 — Via Scoop Package Manager (Bebas Blokir Browser & Auto-Update):**
```powershell
scoop bucket add omni https://github.com/NourAnisa/omni-agent
scoop install omni/omni-agent
```

**Cara 3 — Unduh Manual dari GitHub Releases:**
- 📦 **[Bundel ZIP Windows — Direkomendasikan (`OmniAgent-Windows-*.zip`)](https://github.com/NourAnisa/omni-agent/releases/latest)** *(berisi Installer + Portabel 1-File)*
- 🛠️ **[Installer Windows User-Mode (`OmniAgent-Setup-*.exe`)](https://github.com/NourAnisa/omni-agent/releases/latest)**
- 🚀 **[Portabel 1-File (`OmniAgent.exe`)](https://github.com/NourAnisa/omni-agent/releases/latest)** *(langsung klik ganda tanpa install)*

> **Catatan Unduh Manual `.exe`:** Karena Omni Agent adalah proyek open-source baru tanpa sertifikat berbayar (Code Signing), Chrome/Thorium kadang menampilkan peringatan *"This file is dangerous"*. Gunakan **Cara 1 (PowerShell)**, **Cara 2 (Scoop)**, atau unduh file **`.zip`** untuk bebas peringatan. Semua file dilengkapi verifikasi resmi di `SHA256SUMS.txt`.

### 🍏 macOS (Apple Silicon & Intel) & 🐧 Linux (x64 & ARM64)
Jalankan 1 perintah di Terminal (otomatis build binary ringan + membuat **macOS `.app` Bundle** / **Linux `.desktop` Launcher**):
```bash
curl -fsSL https://raw.githubusercontent.com/NourAnisa/omni-agent/main/install.sh | bash
```

---

## 🪶 Perbandingan Ringan & Cepat

| Aspek | **Omni Agent (Rust Native)** | Aplikasi AI Berbasis Electron |
|---|---|---|
| **Ukuran Installer / Binary** | **~5,6 – 6,4 MB** | 120 – 350 MB |
| **Pemakaian RAM Idle** | **~20 – 30 MB** | 300 – 700 MB |
| **Waktu Buka Aplikasi** | **< 0,5 detik** | 3 – 8 detik |
| **API Key Wajib?** | **Tidak** *(AI gratis langsung aktif + auto-start Bansos lokal)* | Umumnya wajib API key berbayar |
| **Privasi Data & Memori** | **100% Lokal** (`~/.omni-agent/`) | Cloud |

---

## ✨ Fitur Unggulan

### 🧠 Kecerdasan AI & Multi-Model Otomatis
- **Langsung Pakai Tanpa API Key:** Dilengkapi fallback AI gratis (`free_llm7`) dan **auto-start Bansos Router lokal** di background (45+ model gratis aktif; model mati/pro otomatis disaring + tampil kecepatan `ms`).
- **Mode Pintar+ (`🧠`) & Dewan 3 AI (`🤝`):** 1 tombol siklus untuk memilih mode Normal, verifikasi 2-tahap (*Draft → Kritik & Sempurnakan*), atau **Musyawarah 3 Model Paralel** untuk jawaban paling akurat.
- **Auto-Baca Link Website & Transkrip YouTube Penuh (`[MM:SS]`):** Kirim link artikel atau video YouTube — Omni Agent otomatis menarik isi & transkripnya sehingga **semua model gratis** bisa langsung meringkasnya.
- **Auto-Cari Internet Live & Auto-Verify Kode:** Pencarian web keyless otomatis + cek syntax Python/JavaScript otomatis sebelum kode diserahkan.
- **Local Workspace RAG ("Otak Folder Pribadi"):** Pencarian cepat (<20ms, 0 database berat) ke folder proyek & dokumen lokal lengkap dengan kutipan nama file.

### 🎨 Multimodal, Produktivitas & Kreativitas
- **Auto-Generate Gambar Natural:** Cukup ketik *"buatkan gambar koceng lucu"* (tanpa perintah `/gambar`) → langsung menghasilkan gambar HD gratis + tombol **💾 Download Gambar**.
- **1-Klik Screen Vision (`📷`):** Ambil tangkapan layar native Windows GDI (~30ms) dan kirim langsung ke model Vision gratis.
- **Baca PDF, Word (`.docx`), Excel (`.xlsx`), & PowerPoint (`.pptx`) Lokal:** Cukup *drag & drop* file ke kotak chat (ekstraksi teks 100% lokal pure-Rust).
- **Export 1-Klik ke Word (`.doc`), PDF, & Excel (`.csv`)** + **▶ Live Preview HTML/Web App** (sandboxed ala Claude Artifacts).
- **Suara Natural Neural Voice (`🔊`) & Mode Hands-Free (`🎙️ Auto`):** Otomatis memilih suara Neural manusia (*Microsoft Gadis / Ardi Natural*) dan bisa diajak mengobrol tanpa klik berulang.
- **Asisten Cepat Clipboard (`📋`)** (*Terjemahkan, Ringkas, Perbaiki Bahasa, Balas Sopan*) + **Global Hotkey `Alt + Space`** dari aplikasi mana saja.

### 🌐 Ekosistem, Memori, & Omnichannel
- **Memori Persisten & Auto-Learn:** Menyimpan profil (`USER.md`), kepribadian (`SOUL.md`), memori jangka panjang (`MEMORY.md`), dan *learned skills* — lengkap dengan **💾 Backup & Restore 1-Klik**.
- **Swarm Parallel Workers:** Jalankan beberapa sub-agent secara paralel dengan isolasi Git Worktree.
- **Browser Extension (Chrome/Edge/Brave Side Panel):** Folder [`browser-extension/`](browser-extension/) siap muat sebagai *Unpacked Extension*.
- **QR Code Pairing HP (Android & iPhone PWA):** Scan QR di menu *Automations & Hub* untuk memakai Omni Agent dari HP di Wi-Fi yang sama.
- **Plugins, Skills & BLA Defense (`qybaihe/bla`):** Mendukung MCP stdio server + bundel skill Blue Defense [`skills/blind-llm-agents.md`](skills/blind-llm-agents.md).
- **Auto-Update 1-Klik (`✨`):** Otomatis mendeteksi rilis terbaru di GitHub.

---

## 🛡️ Keamanan (*Hardened*)

Omni Agent dirancang dengan prinsip *Local-First & Zero-Trust*:
- **Anti-CSRF & Strict Origin/Host Guard:** Memblokir (`HTTP 403`) semua situs eksternal yang mencoba memanggil API lokal (`127.0.0.1:18790`) serta mencegah *DNS Rebinding*.
- **Kunci URL Auto-Updater:** Hanya mengizinkan file `.exe` resmi dari `https://github.com/NourAnisa/omni-agent/releases/download/`.
- **Proteksi SSRF & Path Traversal:** Memblokir akses ke `127.0.0.1`, `169.254.169.254`, jaringan internal, dan file di luar workspace.
- **Mode Aman (`🛡️ Safe`) vs Mode Turbo (`⚡ Turbo`):** Kendali penuh sebelum agent mengubah file atau menjalankan perintah terminal.
- **HTTP Security Headers:** `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, dan batas body 16 MB.

---

## 🛠️ Build dari Source

Pastikan [Rust](https://rustup.rs/) (`cargo`) sudah terpasang:
```bash
git clone https://github.com/NourAnisa/omni-agent.git
cd omni-agent
cargo build --release -p agent-server --bin omni-desktop -p agent-cli --bin omni
```

Binary hasil kompilasi berada di `target/release/omni-desktop` dan `target/release/omni`.

### Struktur Workspace (11 Crates)
- `agent-proto` — Konfigurasi (`~/.omni-agent/config.toml`), tipe pesan, dan routing role
- `agent-llm` — OpenAI-compatible multi-provider router, multimodal vision, context compaction, & failover
- `agent-memory` — Memori lokal persisten (`SOUL.md`, `USER.md`, `MEMORY.md`, transcripts, skills)
- `agent-tools` — 13 built-in tools (hashline read/edit, shell, git, YouTube transcript, keyless web search)
- `agent-core` — ReAct loop, Auto-Image, Local RAG, 3-AI Council, Pintar+, Auto-Verify, & Swarm
- `agent-server` — Axum HTTP/WS/SSE daemon, Win32 GDI capture, local PDF/DOCX extractor, & Native WebView2 Desktop
- `agent-cli`, `agent-mcp`, `agent-sandbox`, `agent-scheduler`, `agent-gateway`

---

## 📄 Lisensi

Dirilis di bawah lisensi [MIT](LICENSE). Bebas digunakan, dimodifikasi, dan dibagikan.
