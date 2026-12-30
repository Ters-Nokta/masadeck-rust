# Rust geçiş ilerleme kaydı

Güncelleme: 30 Aralık 2026

## Bu turda oluşturulan

- `rust/` içinde ayrı Axum/Tokio crate'i; Node sunucusuna dokunmadan yan yana test edilecek.
- Loopback-only statik sunucu: `127.0.0.1:8789` (8787 mevcut Node sunucusuna ayrılmış durumda).
- `web/` ve `shared/` için canonical path kontrolü; `server/` ve `data/` gibi dizinlere statik erişim yok.
- Local Host/Origin/Fetch-Metadata kapısı ve mevcut güvenlik başlıklarının ilk karşılığı.
- `/api/health` kısmi geçiş durumunu açıkça bildiriyor.
- `shared/catalog.js` kaynaklı 166 widget ve 17 entegrasyon sözleşmesi JSON'a çıkarıldı; Rust unit testleri için veri sözleşmesi eklendi.
- WebSocket protokol sabitleri, mesaj adları ve sınırlar `protocol.rs` içinde kayıt altına alındı.
- Root `rust-kontrol.cmd`, Windows'ta `cargo check` ve `cargo test` çalıştırmak için eklendi.
- Tasarım katmanı; içerik/işlevsel krom ayrımı, sınırlı Liquid Glass kullanımı, temalar ve erişilebilirlik ilkeleriyle iyileştirildi.

## Derleme durumu

Bu çalışma ortamında `cargo` ve `rustc` bulunmuyor. `https://index.crates.io/config.json` DNS çözümlemesi de başarısız. Bu nedenle Rust kodu burada derlenmiş/test edilmiş değildir. Windows üzerinde `rust-kontrol.cmd` çalıştırılmadan derleme başarısı iddia edilmemelidir.

## Node.js kaynak kodunda korunmaya devam eden sistem

`baslat.cmd`, `package.json`, `server/`, `android/`, `shared/catalog.js`, `data/` ve mevcut API/WebSocket davranışı değiştirilmedi. Bu Rust slice'ı varsayılan başlangıç haline getirilmedi.

## Sonraki geçiş kapıları

1. Windows'ta `rust-kontrol.cmd` çıktısını doğrula; compile/test hatalarını kapat.
2. Kullanıcı bilgisayarındaki `masadeck-report.txt` üzerinden gerçek süreç RAM kullanımını belirle.
3. HTTP route'ları, state/config/DPAPI secret depolama ve statik medya akışlarını Node karakterizasyon testleriyle birebir eşleştir.
4. PBKDF2 eşleştirme, sertifika/key reuse ve TLS 1.2 telefon kapısını taşı; Android certificate pinning'i fixture ile doğrula.
5. WebSocket uyumluluğu (256 KiB, 200 msg/s, 80 subscription, PCM binary, 4001 close) ve widget operation allowlist'ini taşı.
6. Entegrasyonlar, FFmpeg media, upload, UDP keşif, Windows API köprüsü ve Android uçtan uca doğrulaması.
7. Aynı Windows donanımında başlangıç/5/30/60 dk bellek, CPU, gecikme ve açılış karşılaştırması.
8. Tüm geçiş testleri tamamlanmadan Node kodunu kaldırma veya `baslat.cmd` hedefini değiştirme.


## 30 Aralık 2026 — ikinci geçiş dilimi

- Rust 8789 artık tarayıcıya bakan ön kapı; Node 8787 geçiş süresince yetkili işlev motoru olarak kalıyor.
- `/`, `/panel`, `/web/*`, `/shared/*` dosyaları Rust tarafından doğrudan diskten stream edilerek sunuluyor.
- Statik olmayan HTTP istekleri sabit loopback Node adresine stream ediliyor; kullanıcıdan gelen Host/Origin upstream hedefini seçemiyor.
- `/ws` yerel yönetici bağlantısı Rust üzerinden Node hub'a tünelleniyor; Node tarafındaki widget izinleri, abonelik ve hız sınırları korunuyor.
- `baslat-rust.cmd` eklendi: gerekirse Node uyumluluk motorunu başlatıyor, ardından Rust release gateway'i çalıştırıyor.
- Bu bir uyumluluk köprüsüdür; Node işlevlerinin Rust'a taşındığı iddia edilmez. Telefon HTTPS/eşleştirme hâlâ Node üzerinde.
- Büyük HTTP istek/yanıt gövdeleri gateway'de belleğe bütünüyle alınmadan stream edilir. İki süreç birlikte çalıştığı için şu aşamada RAM tasarrufu iddiası yoktur.

## 30 Aralık 2026 — Rust WebSocket çift yönlü aktarım doğrulaması

- Windows kullanıcısının gerçek yerel testinde Rust `8789` üzerinden Node `8787` WebSocket hub'ına bağlanıldı.
- İlk Node kaynaklı `layout` metin mesajı Rust üzerinden istemciye ulaştı (ölçülen test mesajı 3.304 bayt).
- İstemciden Rust üzerinden `{"t":"sub","ids":[]}` gönderildi; Node kaynaklı `{"t":"map","m":{}}` yanıtı Rust üzerinden geri alındı.
- Bu test bir yerel yönetici oturumunda gerçek çift yönlü tüneli kanıtlar; Android TLS/telefon WebSocket'i, tüm operation türleri veya tüm widget davranışları için uçtan uca onay değildir.
- Sonraki Rust sınır katmanı: 200 veri mesajı/saniye/oturum sınırı, abonelik listesini ilk 80 kimlikle sınırlama ve WebSocket close frame kodu/açıklamasını (özellikle 4001 cihaz kaldırma) iki yönde koruma.
- Node tarafındaki yetkilendirme, widget operation dispatch, cihaz oturumu, telefon TLS/eşleştirme ve veri üretimi bu dilimde hâlâ yetkili kaynaktır.


## 30 Aralık 2026 — Rust State/Config gölge okuma dilimi

- `rust/src/store.rs` eklendi: Node `store.js` ile aynı data dizini seçimi, primary -> `.bak` -> defaults kurtarma sırası ve üst düzey sığ birleştirme.
- Varsayılan config sayfaları ve state alanları Rust'a taşındı.
- `/api/rust/store/health` yalnızca okuma kaynağı/byte/key sayısını verir; config verisi, cihaz hash'leri veya sırlar HTTP yanıtına dahil değildir.
- `secrets.json` okunmaz; DPAPI protect/unprotect hâlâ Node köprüsünün sorumluluğundadır.
- Bu dilim salt okunurdur (`writes_enabled=false`); Node mevcut dosyaların tek yazıcısı olmaya devam eder. Yazma/flush geçişi, dosya atomikliği ve Windows davranışı ayrıca karakterizasyon testlerinden sonra yapılacaktır.
