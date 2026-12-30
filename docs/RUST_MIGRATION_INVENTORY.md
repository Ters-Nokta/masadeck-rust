# Rust geçişi — uyumluluk envanteri ve çalışma kaydı

Tarih: 30 Aralık 2026

> Bu belge kaynak koddan çıkarılmış geçiş sözleşmesidir. Henüz Rust uygulaması değildir. Eski Node.js uygulaması, eşdeğer Rust davranışı doğrulanmadan kaldırılmamalıdır.

## Ortam durumu

- Node.js: v22.16.0 mevcut.
- `cargo`: mevcut değil (`cargo: command not found`).
- `rustc` ve `rustup`: mevcut değil.
- `https://index.crates.io/config.json` ve `https://static.rust-lang.org/dist/channel-rust-stable.toml` erişimleri DNS çözümlemesinde başarısız oldu.
- Bu nedenle bu çalışma ortamında Rust bağımlılıklarını indirmek, derlemek veya test etmek mümkün değil. Derlenmemiş Rust kodunu üretime hazırmış gibi eklemek güvenli değil.

## Çalıştırma ve ağ sözleşmesi

- Yerel düzenleyici: `127.0.0.1:8787`; yalnızca loopback erişimi, Host/Origin ve Fetch Metadata denetimi.
- Telefon paneli: HTTPS, varsayılan `8788`; LAN dinleme ayarı kullanıcı tarafından açılır.
- UDP keşif: `MASADECK?` sorgusuna JSON cevap (uygulama başlangıç/keşif kodunda korunmalı).
- TLS sertifikası ve parmak izi mevcut `data/` durumundan okunmalı; Android sertifika sabitlemesi bozulmamalı.
- Statik dosya kökleri `web/` ve `shared/`; telefon tarafına yönetici dosyaları açılmamalı.
- Güvenlik başlıkları: nosniff, no-referrer, no-store ve mevcut CSP semantiği.

## HTTP uç noktaları (kaynak: `server/index.js`)

### Yerel yönetici kapısı

GET: `/api/state`, `/api/apps`, `/api/open`, `/api/screens`, `/api/screen?i=`, `/api/uyandirma`, `/api/geo?q=`, `/spotify/login`, `/spotify/cb`; statik panel/yönetici dosyaları ve `/art/`, `/icon/`, `/app/`, `/photo/`, `/frame/`, `/cam/`, `/video/`, `/screen/` medya yolları.

POST: `/api/up`, `/api/push/:id`, `/api/notify`, `/api/config`, `/api/integ`, `/api/scene`, `/api/pair`, `/api/pair/stop`, `/api/device/remove`. Kodun devamındaki eşleşme ve eylem dalları taşınırken birebir çıkarılmalı; bu liste yalnızca açıkça görülen route adlarını kapsar.

### Telefon kapısı

POST: `/api/pair`, `/api/up`, `/api/uyandi`.

GET: `/api/me`, `/api/kanit?n=`, `/api/uyandir`; statik panel ve medya uçları. Eşleşmiş cihaz çerezi ve cihaz yetkisi zorunludur. Upload için Origin aynı HTTPS host olmalıdır.

### Eşleştirme / güvenlik

- `/api/kanit`: 32 karakter hex nonce doğrulaması ve PBKDF2-SHA256 kanıtı; 200.000 tur sözleşmesi devam notunda belirtilmiştir.
- `/api/pair`: süreli, deneme sayısı sınırlı eşleştirme kodu; QR, URL ve sertifika parmak izi üretir.
- Cihaz çerezi SHA-256 özetiyle eşleştirilir; ham token saklanmaz.
- Telefon payload'larından komut, yerel yol, kamera adresi ve benzeri gizli alanlar çıkarılmalıdır.

## WebSocket sözleşmesi

Kaynaklar: `server/ws.js`, `server/hub.js`.

- RFC 6455 el sıkışması; metin ve ikili çerçeveler, ping/pong, parçalı mesaj, 256 KiB mesaj sınırı.
- Gelen JSON türleri: `sub` (en fazla 80 widget kimliği), `face`, `op`.
- Giden JSON türleri: `layout`, `map`, `d`, `r`, `toast`, `rev`, `page`.
- Ses PCM ikili çerçevesi: ilk 4 bayt little-endian örnekleme hızı, devamı PCM verisi.
- Cihaz bağlantısı kaldırılırken `4001` kapatma kodu.
- İstemci başına saniyede en fazla 200 mesaj; geri basınç kontrolleri korunmalı.
- Widget izinleri `BY[type].ops` ve `opNames` ile doğrulanır; yalnızca mesaj isimlerini taşımak yeterli değildir.

## Widget ve entegrasyon kapsamı

- `shared/catalog.js` içinde 166 katalog girdisi vardır. `CATALOG` dizi benzeri yapı olduğundan `Object.keys()` indeksleri döndürür; gerçek kayıt sayısı `CATALOG.length` üzerinden doğrulanmalıdır.
- Katalog ve varsayılanlar ilk geçişte tek kaynak olarak korunmalı; widget veri kaynakları `server/hub.js`, `server/bridge.js`, `server/integ.js`, `server/obs.js`, `server/mqtt.js`, `server/video.js`, `server/screen.js`, `server/local.js` ve `server/net.js` üzerinden tek tek eşlenmelidir.
- Entegrasyonlar: OBS, Spotify, MQTT, OSC, Home Assistant, Klipper ve katalogda tanımlı diğer servisler. Her entegrasyonun hata, yeniden bağlanma, kimlik bilgisi ve yenileme davranışı korunmalı.
- `android/` ve mevcut APK/sertifika sabitleme akışı değişmeden kalmalı.

## Önerilen Rust modül sınırları

1. `config_store`: JSON yapılandırma, gizli anahtarlar, atomik yazma ve durum migrasyonu.
2. `http_local`: 8787 yerel yönetici kapısı, statik dosyalar ve yönetici API'leri.
3. `http_device`: TLS 8788, cihaz kimliği, eşleştirme ve telefon API'leri.
4. `ws_protocol`: RFC 6455, mesaj tipleri, sınırlar, ikili PCM ve 4001 kapanışı.
5. `widget_runtime`: 166 widget kataloğu, abonelik, cache, geçmiş ve izinli işlemler.
6. `integrations`: OBS/Spotify/MQTT/OSC/Home Assistant/Klipper ve diğer bağlantılar.
7. `windows`: mevcut C#/PowerShell köprüsünün yerini alacak Windows API adaptörleri.
8. `discovery`: UDP keşif ve `MASADECK?` cevabı.

## Geçiş doğrulama kapıları

Her modül için önce Node davranışını karakterizasyon testleriyle sabitle; sonra Rust eşdeğerini aynı fixture'larla doğrula. Eşleşme, Android sertifika pinning, tüm HTTP cevapları, WebSocket sırası/formatı, 166 widget, geçmiş veri, dosya aktarımı, ses, ekran/video akışı ve Windows eylemleri doğrulanmadan Node kodunu kaldırma.

Bellek karşılaştırması Windows üzerinde aynı fixture ve kullanım senaryosuyla yapılmalı: başlangıç RSS/working set, 5/30/60 dakika, eşzamanlı telefon sayısı, aktif widget sayısı, video/ses akışı, CPU, gecikme ve açılış süresi. Güncelleme sıklığını düşürerek tasarruf sağlanmamalı.
