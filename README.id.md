# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

Dokumen ini merupakan terjemahan Bahasa Indonesia dari [README bahasa Inggris](README.md), yang menjadi rujukan utama.

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — Integrasikan chat ke aplikasi Anda.](assets/masthead.svg)

**[Cobalah](#try-it) · [Hubungkan aplikasi](docs/CONNECT-AN-APP.md) · [Semua panduan](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![Lisensi: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Buat satu integrasi chat untuk beberapa platform.**

Soulsteads Chat Connector adalah SDK Rust untuk menghubungkan aplikasi Anda sendiri ke Slack, Telegram, Discord, dan platform chat lain yang didukung. Gunakan kembali logika penanganan pesan, sementara pustaka menerima pesan, menyesuaikan balasan, dan mengirimkannya kembali ke percakapan asal. Aplikasi Anda mengendalikan akses, perilaku, dan hosting. Ini bukan bot mandiri atau runtime agen.

[Gunakan SDK](#use-it-in-your-app) · [Coba contoh](#try-it)

[![Test bench browser desktop yang menampilkan langkah alat yang selesai, balasan berformat, dan pemeriksaan yang berhasil dilakukan penyedia](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*Ditampilkan: [test bench lokal penyedia web](docs/TEST-HARNESS.md) dengan agen uji deterministik, bukan aplikasi chat mandiri.*

<a name="what-you-can-build"></a>
## Yang dapat Anda buat

- **Satu asisten bantuan untuk dua kelompok pengguna.** Izinkan tim Anda bertanya di Slack dan komunitas Anda bertanya di Discord. Gunakan logika tanya-jawab yang sama untuk keduanya; balasan tetap berada pada thread atau pesan asal.
- **Alur kerja chat yang menangani berkas.** Izinkan seseorang mengirim tangkapan layar disertai pertanyaan, lalu kirim laporan kembali dalam percakapan yang sama. Gunakan antarmuka lampiran bersama di platform yang mendukungnya, alih-alih menambahkan logika unggah untuk setiap aplikasi chat.
- **Kemajuan yang dapat diikuti pengguna.** Saat agen bekerja, tampilkan indikator mengetik atau pembaruan singkat mengenai aktivitasnya jika didukung platform. Tulis balasan satu kali dalam Markdown dan biarkan konektor menyesuaikan formatnya.
- **Chat di dalam aplikasi Anda sendiri.** Gunakan penyedia web dengan logika balasan yang sama seperti integrasi chat Anda. Anda mempertahankan kendali atas autentikasi, antarmuka browser, dan riwayat yang tersimpan.

Tambahkan penyedia sesuai kebutuhan tanpa mengubah cara aplikasi memutuskan apa yang dilakukan terhadap suatu pesan. Setiap penyedia tetap membutuhkan konfigurasi tersendiri.

<a name="try-it"></a>
## Cobalah

Jelajahi indikator mengetik, pembaruan alat, dan balasan berformat pada test bench lokal penyedia web yang ditampilkan di atas.

[Jalankan contoh Telegram](docs/RUST-QUICKSTART.md#try-it) agar bot khusus menjawab ping privat dari satu pengguna yang diizinkan.

**Kompatibilitas Linux:** Ubuntu x86-64 dan ARM64 lulus uji dasar paket native v0.2.1. Installer suite v0.2.0 lulus pengujian di Arch x86-64; executable Linux v0.2.1 juga menampilkan versinya di Arch. Omarchy diperkirakan berfungsi dengan prasyarat yang sama (glibc 2.34+, Bash, curl, tar, coreutils, dan sertifikat CA), tetapi belum diuji secara terpisah. Perintah suite hanya menginstal alat uji pengembang lokal pada versi stabil yang dipatok; tidak memulai layanan atau menerbitkan crate.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## Konfigurasi penyedia

| Aplikasi chat | Penerimaan | Balasan | Konfigurasi |
| --- | --- | --- | --- |
| Telegram | Polling Bot API | Pesan asal dan topik forum | [Telegram](docs/TELEGRAM.md) |
| Slack | Webhook Events API yang ditandatangani | Thread asal atau thread baru pada pesan asal | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Pesan asal di kanal atau thread-nya | [Discord](docs/DISCORD.md) |
| Mattermost | WebSocket bot | Kanal dan thread asal | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Sinkronisasi inkremental pada ruang yang sudah dimasuki dan tidak dienkripsi | Peristiwa dan thread asal | [Matrix](docs/MATRIX.md) |
| WhatsApp | Webhook Business Cloud API yang ditandatangani | Balasan dengan kutipan kepada kontak pribadi satu lawan satu asal | [WhatsApp Business](docs/WHATSAPP.md) |
| Chat web | API penyedia dalam proses yang bersifat opsional | Ruang atau thread asal yang dimiliki aplikasi | [Chat web](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## Gunakan di aplikasi Anda

Lihat [panduan rilis SDK dan fixture pengembangan](docs/RELEASES.md) untuk paket native dan arsip kode sumber Cargo mandiri.

[Tambahkan crate dan aktifkan penyedia yang Anda butuhkan](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Hubungkan penyedia](docs/CONNECT-AN-APP.md) · [Semua panduan](docs/README.md)

Setelah aplikasi dapat mengirim balasan, tambahkan [berbagi berkas](docs/ATTACHMENTS.md),
[progres agen](docs/TURNS.md), atau [perintah chat](docs/COMMANDS.md) sesuai kebutuhan.

Setiap penyedia memerlukan konfigurasi akun sendiri. Jika Anda ingin menghubungkan agen pemrograman yang sudah ada ke chat alih-alih mengembangkan aplikasi, pertimbangkan [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging).

*Bagian dari [infrastruktur Soulsteads untuk tim agen](https://github.com/soulsteads/soulsteads); tidak memerlukan produk lain.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
