# Değişiklikler (30 Aralık 2026)

- `server/local.js`: Claude/Codex toplamlarına artık girmeyecek mesajlar ve 26 saati geçen oturum dosyaları bellekten atılıyor. 1 MB'lık okuma tamponu tekrar kullanılıyor.
- `server/uyan.js`: VirtualBox host-only kartlarının MAC adresi (0a:00:27) uyandırma listesine girmiyor.
- `test/bellek.test.mjs`: yeni test.

## Ölçüm (Linux, Node 22, 200.000 eski mesajlık yapay kayıt)
Taramadan sonra tutulan heap: önce 26,2 MB, sonra 0,1 MB. Gerçek bilgisayardaki toplam RAM ölçülmedi.

## Testler
59 test: 50 geçti, 1 atlandı, 8 kaldı. Aynı 8 test değişiklikten önce de kalıyordu (Windows olmayan ortam olası neden, doğrulanmadı).

## Yapılmayanlar
Rust'a taşıma, Android değişikliği, Windows üzerinde ölçüm ve Wake-on-LAN denemesi.

## Tasarım
`web/style.css` ve `web/admin.css` sonuna Apple tarzı katman eklendi (apple-design ve apple-style-ui rehberlerinden). Dark, Light (kagit) ve OLED korunur. HTML ve JS değişmedi. Düzenleyici Linux Chromium ile koyu ve açık temada görüldü.

- `server/integ.js`: Node.js 26'nın IP adresi için TLS SNI (`servername`) vermeyi reddetmesi düzeltildi. IMAP TLS bağlantısında SNI yalnızca DNS adıysa gönderiliyor; IPv4/IPv6 literalinde atlanıyor.
- `test/kur.mjs`: FFmpeg bulunmadığında test yardımcısı artık `spawn` kaynaklı işlenmemiş hata üretmiyor; gerekli bağımlılığı açıklayan açık bir test hatası veriyor.

## Rust ve Apple arayüzü çalışması (30 Aralık 2026)
- `rust/`: Node.js ile yan yana denenmek üzere Axum/Tokio tabanlı ilk statik sunucu dilimi eklendi. Yalnızca 127.0.0.1:8789 dinler, mevcut `web/` ve `shared/` dosyalarını güvenli yol denetimiyle sunar, `/api/health` sağlar.
- `docs/rust/widget-contract.json`: `shared/catalog.js` kaynağından otomatik üretilmiş 166 widget, 17 entegrasyon, tuş tipi ve atlananlar sözleşmesi.
- `rust/src/catalog.rs`, `protocol.rs`: widget sayısı/benzersiz kimlikler, entegrasyon anahtarları ve WebSocket sınırları için Rust testleri/sabitleri.
- `rust-kontrol.cmd`: Windows'ta cargo check + cargo test.
- `web/apple.css`: SudewaJay Apple Design HIG/Liquid Glass ilkeleriyle işlevsel kromda sınırlı cam, odak/reduced-motion/reduced-transparency ve dokunma hedefleri. Dark, kagit, OLED ve kullanıcı vurgu rengi korundu.
- `docs/APPLE_DESIGN_NOTES.md`, `docs/rust/http-route-contract.md`, `docs/rust/ws-contract.md`, `docs/RUST_MIGRATION_PROGRESS.md` eklendi.
- `README.md` deneysel Rust diliminin üretim sunucusu olmadığını açıkça belirtiyor. `baslat.cmd` ve Node.js davranışı değiştirilmedi.

### Doğrulama durumu
- Widget sözleşmesi Node.js ile üretildi: 166 katalog girdisi ve 17 entegrasyon anahtarı.
- Mevcut Node testleri bu Linux ortamında Windows'a özgü uygulama keşfi/pencere yolları nedeniyle bazı testlerde başarısız oldu; tam test komutu da süre sınırına takıldı. Windows'ta kullanıcı çıktısı ayrıca alınmalı.
- Bu çalışma ortamında `cargo`/`rustc` yok ve crates.io DNS çözümlemesi başarısız; Rust derlemesi burada yapılamadı. Windows'ta `rust-kontrol.cmd` çıktısı bekleniyor.

## Rust geçişi — çalışma alanı kolaylığı (30 Aralık 2026)
- Proje köküne Cargo workspace `Cargo.toml` eklendi. Böylece `masadeck-main` kökünde `cargo check`, `cargo test` ve `cargo build --release` komutları manifest aramadan çalıştırılabilir.
- `rust-kontrol.cmd`, kök dizinden workspace kontrolü, testleri ve release derlemesini sırayla çalıştıracak şekilde güncellendi.
- Rust crate minimum sürümü `1.85` olarak belirtildi (Tokio güncel 1.x serisinin MSRV gereksinimi için).
- Bu düzenleme sadece geliştirme kolaylığıdır; Rust dilimi hâlâ deneysel/yan yana çalışır, Node üretim sunucusunun yerine geçmez.
