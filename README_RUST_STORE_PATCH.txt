MasaDeck Rust Store atomik yazma çekirdeği — patch paketi

Paket içeriği:
- rust/src/store.rs (tek dosya değişikliği)
- RUST_STORE_ATOMIC_WRITE_GUNCELLEME.md (teknik not)

Mevcut Rust kaynaklarının üzerine uygular. WebSocket, main.rs, http_local.rs veya Node.js kodunu değiştirmez.
Node store.js canlı yazıcı olarak kalır; yeni Rust yazma fonksiyonları henüz route/iş akışına bağlı değildir.

Windows PowerShell:
1) Rust Gateway penceresinde Ctrl+C.
2) ZIP'i Masaüstüne çıkar.
3) cd "$env:USERPROFILE\Desktop\masadeck-main"
4) cargo clean -p masadeck-rust --manifest-path .\rust\Cargo.toml
5) cargo test --manifest-path .\rust\Cargo.toml
6) cargo build --release --manifest-path .\rust\Cargo.toml

Beklenen test sayısı: 23 (15 önceki WebSocket/HTTP/katalog + 4 önceki Store + 4 yeni yazıcı testi).
Test başarısızsa Release'i başlatmayın; tam hata çıktısını paylaşın.
