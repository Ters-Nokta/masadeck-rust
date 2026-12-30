# MasaDeck devam notu (30 Aralık 2026)

**Bu dosyayı okuyan yapay zekâya:** Herhangi bir işe başlamadan önce tamamını oku, sonra `DEGISIKLIKLER.md` dosyasına bak. Anladığını 5-6 cümleyle özetle ve "Sıradaki işler" bölümünden başla. Kullanıcıyla Türkçe konuş.

## Proje
Android telefonu Windows bilgisayarın dokunmatik kontrol paneline çevirir. Sunucu Node.js 22+ (npm paketi yok), Windows köprüsü PowerShell + C# (`server/win/`), arayüz `web/`, widget kataloğu `shared/catalog.js` (166 widget), Android uygulaması `android/`. Depo: github.com/oesfcelik/masadeck

## Amaç
1. **Bellek:** Kullanım yaklaşık 1 GB olarak bildirildi. Hiçbir özellik kaybetmeden olabildiğince düşür.
2. **Rust:** Sunucuyu motoruna kadar Rust'a taşı (Tokio, Axum, Serde, tracing; LTO'lu release derleme; az bağımlılık).
3. **Wake-on-LAN:** Telefondan bilgisayarı açma çalışmıyor. Gerçek nedeni bul ve düzelt.
4. **Tasarım:** Panel ve düzenleyici Apple tarzı olsun; Dark, Light (`kagit`) ve OLED temaları korunsun.
5. **Teslim:** Projenin tamamı ZIP olarak.

## Değişmez kurallar
- GitHub'a **asla** push, commit veya PR yapma.
- **Sıfır özellik kaybı:** widget, grafik, geçmiş veri, API, WebSocket, Android, yapay zekâ entegrasyonları ve ayarlar aynen kalacak. Güncellemeleri yavaşlatarak bellek "kazanma".
- Denenmemiş şeye "çalışıyor" deme; ölçülmemiş sayı verme.
- Rust karşılığı test edilmeden eski Node kodunu silme.

## Kullanıcının bilgisayarı
MSI B460M-A PRO (MS-7C88), BIOS 1.A0 (2024-07-08), i5-10400F, RTX 2060 Ventus, Realtek PCIe GbE, Windows 11, VirtualBox sanal kartları kurulu. Claude Code yok.

## Şimdiye kadar yapılanlar
- `server/local.js`: eski Claude/Codex mesajları ve oturum dosyaları artık bellekte tutulmuyor. Yapay testte (200.000 eski mesaj) tutulan heap 26,2 MB'tan 0,1 MB'a indi.
- `server/uyan.js`: VirtualBox host-only MAC adresleri (0a:00:27) uyandırma listesinden çıkarıldı.
- `web/style.css`, `web/admin.css`: sonlarına Apple tarzı katman eklendi. HTML/JS değişmedi.
- `test/bellek.test.mjs` eklendi.
- Testler (`node --test test/*.test.mjs`, Linux): 59 test, 50 geçti, 1 atlandı, 8 kaldı. Aynı 8 test değişiklikten önce de kalıyordu; Windows olmaması olası neden, doğrulanmadı.

## Bulgular
- Kaynağı belli olmayan 1 GB'ı düzeltilen sızıntının tek başına açıklaması beklenmiyor.
- GPU geçmişine her örneğin iki kez eklenmesi **hata değil**: GPU 2 sn'de bir okunuyor, grafik CPU ile aynı 2 dakikayı gösteriyor.
- `hub.js` önbelleği 400 kayıtla sınırlı; süre aşımı (TTL) yok.
- Android sihirli paketi doğru (102 bayt, yayın ve doğrudan adres, port 9 ve 7). İncelenen kodda uyandırmayı tek başına engelleyen hata görülmedi. BIOS/Windows ayarları şüpheli (ErP, Hızlı Başlatma, Realtek kapalıyken uyandırma); **doğrulanmadı**.

## Henüz yapılmayanlar
Rust'ın hiçbir parçası; Windows'ta bellek, CPU, açılış süresi, gecikme ve 30-60 dk sızıntı ölçümü; gerçek telefonda panel; OLED ve 166 widget'ın tek tek kontrolü; uyandırma denemesi; performans raporu.

## Sıradaki işler
1. Ortamı kontrol et: `cargo --version` ve paket sunucularına erişim. Yoksa açıkça söyle.
2. Kullanıcıdan `masadeck-report.txt` iste. Üretmek için MasaDeck açıkken yönetici PowerShell'de:
   `powershell -ExecutionPolicy Bypass -File .\araclar\masadeck-diagnose.ps1`
   (Betik henüz denenmedi. Raporda MAC ve IP var, herkese açık paylaşılmamalı.)
3. Rapora göre hangi sürecin belleği tükettiğini belirle; taşıma sırasını buna göre seç.
4. Uyumluluk envanteri çıkar: tüm uç noktalar (`server/index.js`), WebSocket mesajları (`server/hub.js`, `server/ws.js`), her widget'ın veri kaynağı.
5. Rust'ı parça parça kur: statik dosyalar ve API → kimlik ve eşleştirme → WebSocket → sistem verileri → Windows köprüsü (PowerShell yerine doğrudan Windows API). Her parçada test et.
6. Windows'ta önce/sonra ölç, rapor yaz, ZIP'le.

## Rust'ta korunması gerekenler (tam liste koddan çıkarılmalı)
- Kapılar: 127.0.0.1:8787 (düzenleyici), 8788 HTTPS (telefon). UDP keşif: `MASADECK?` sorusuna JSON cevap.
- Eşleştirme: `/api/kanit` (PBKDF2-SHA256, 200.000 tur), `/api/pair`, çerez. Android sertifika parmak izini sabitliyor: mevcut `data/` sertifikası ve eşleştirmeler aynen okunmalı.
- WebSocket: `sub`, `op`, `face` gelen; `layout`, `map`, `d`, `r`, `toast`, `rev`, `page` giden; ses için ikili çerçeve; 4001 kapatma kodu.
- Telefona gizli alanların (komut, yol, kamera adresi) gitmemesi.

## Rust geçişi güncellemesi (30 Aralık 2026)
- Ayrı `rust/` crate'i oluşturuldu; ilk çalışan hedef sadece loopback statik servis ve sağlık uç noktasıdır. Varsayılan `baslat.cmd` Node.js olarak bırakıldı.
- `docs/rust/widget-contract.json` `shared/catalog.js` içinden üretildi; 166 widget ve 17 entegrasyon sözleşmesi bulunuyor.
- `rust/src/protocol.rs` WS isim/sınırlarını kaydeder; gerçek WebSocket implementasyonu değildir.
- `web/apple.css` ile HIG/Liquid Glass uyarlaması panel ve editöre bağlandı; mevcut temalar ve vurgu rengi korunuyor.
- Yardımcı derleme: proje kökünden `rust-kontrol.cmd` veya `cd rust; cargo check; cargo test`.
- Bu ajan ortamında cargo/rustc yok, crates.io DNS yok. Rust derlemesi yapılmadı; asıl Windows makinesinde kontrol şart.

## Sıradaki işler (güncel)
1. Windows proje kökünde `rust-kontrol.cmd` (veya `cargo check`, `cargo test`, `cargo build --release`) ile ilk compile/test hatalarını kapat.
2. Kullanıcı bilgisayarında MasaDeck açıkken `araclar\\masadeck-diagnose.ps1` çalıştır; `masadeck-report.txt` raporuna göre gerçek RAM tüketen süreçleri ayır.
3. Node HTTP API'lerini (`docs/rust/http-route-contract.md`) birer birer taşı; JSON fixture ve karakterizasyon testleri yaz.
4. `data/` ayar/sertifika/DPAPI gizli veri biçimini bozmadan config/state katmanını taşı.
5. TLS 8788, pairing/PBKDF2, cookie ve Android pinning; sonra WebSocket ve ses/akış.
6. Entegrasyonlar, Windows API köprüsü, UDP discovery, FFmpeg medya/yükleme; tüm 166 widget davranışını doğrula.
7. Windows aynı donanımda 5/30/60 dk bellek, CPU, açılış ve gecikme karşılaştırması yap.
8. Ancak tam test ve gerçek telefon doğrulaması sonrasında Node başlangıcını değiştir.
