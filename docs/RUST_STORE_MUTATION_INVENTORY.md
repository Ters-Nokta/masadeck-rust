# MasaDeck Config/State mutation envanteri

Kaynak incelemesi: `server/store.js`, `server/index.js`, `server/hub.js`, `server/local.js`, `server/drop.js`, `server/duzen.js`, `server/video.js`, `server/bridge.js`.

Bu envanter Rust Store yazıcısını etkinleştirmeden önce Node tarafındaki bütün kalıcı mutasyon noktalarını görünür kılmak için çıkarıldı. Geçişte hiçbir mutasyon sessizce atlanmamalı.

## Config (`config.json`)

- Başlangıç ve doğrulama: `server/index.js` içindeki `SET` tablosu; sayfalar `clean`, kurallar/sahneler/tema/renk/konum/ağ seçenekleri burada normalize edilir.
- `POST /api/config`: izin verilen config anahtarlarını `SET` ile normalize eder, `saveConfig()` çağırır, gerektiğinde ping, LAN, konum ve widget relayout yan etkilerini tetikler.
- `POST /api/integ`: `config.integ` ekler/günceller/siler. Secret alanlar `setSecret()` yolundan gider; secret olmayan alanlar normal config'e yazılır.
- `POST /api/pair`: LAN'ı açar (`config.lan=true`), config'i kaydeder ve kısa ömürlü eşleştirme oturumu oluşturur.
- `POST /api/device/remove`: `config.devices` içinden cihazı kaldırır, kaydeder ve bağlı oturumu kapatır.
- Telefon HTTPS `POST /api/pair`: doğrulama başarılı olduğunda cihaza `{id,name,hash,at}` ekler, config'i kaydeder ve cihazı eşleştirir. Hash gizli kalmalıdır.
- `server/duzen.js`: scene save/update/delete işlemleri `config.scenes` üzerinde değişiklik yapıp `saveConfig()` çağırır.
- LAN aç/kapat ve başlangıç: `config.lan`, `config.devices`, `config.port`, `config.lanPort` çalışma davranışını etkiler.

## State (`state.json`)

| Alan | Kaynak ve mutasyon | Kalıcı kayıt |
|---|---|---|
| `kv` | `server/hub.js`: `kv.set`; widget başına değerler ve pomodoro toplamı | `saveState()` |
| `push` | `server/hub.js`: `setPush`; son değer ve en fazla 60 geçmiş örneği | `saveState()` |
| `inbox` | `server/hub.js`: `notify`, `inbox.clear` | `saveState()` |
| `focus` | `server/hub.js`: pomodoro tamamlanması | `saveState()` |
| `ctime` | `server/local.js`: foreground uygulama süreleri, en fazla 30 gün | `saveState()` |
| `aprof` | `server/hub.js`: ses profili ekleme/silme | `saveState()` |
| `alias` | `server/duzen.js`: uygulama/pencere eşleştirmesini öğrenme | `saveState()` |
| `notes` | `server/video.js`: video notu ekleme/silme, en fazla 150 kayıt | `saveState()` |
| `scripts` | `server/hub.js`: prompter metnini panodan alma | `saveState()` |
| `drops` | `server/drop.js`: alınan dosya metadata'sı ve yerel yol, widget başına en fazla 12 | `saveState()` |
| `play` | Varsayılan alanda bulunur; kaynakta kalıcı mutasyon noktası ayrıca doğrulanmalı | Henüz doğrulanmadı |

Ek notlar:

- `server/bridge.js` içindeki `bridge.state` çalışma zamanı köprü durumudur; `store.state` ile aynı nesne değildir ve `state.json` alanı sayılmamalıdır.
- `server/hub.js` içindeki `latest`, `hits`, `pauseUntil`, `player`, WebSocket abonelikleri ve arka plan kutuları çalışma zamanı belleğidir; `state.json` değildir.
- `state.drops[*].p` yerel dosya yolu içerir. Telefona gönderilen görünüm `n`, `size`, `at` ile sınırlandırılır; Rust API'leri de yolu telefona sızdırmamalıdır.

## Secrets (`secrets.json`) — ayrı güven sınırı

- `secret(name)`, `setSecret(name, value)`, `hasSecret(name)` yalnızca `server/store.js` üzerinden yönetilir.
- `setSecret` Windows köprüsüne DPAPI `protect`/`unprotect` çağrısı yapar; `secrets.json` şifreli veridir.
- `spotify.refresh`, `obs.pass` ve katalogdaki entegrasyon secret alanları bu ayrı depoda kalmalıdır.
- Config/State Store'un genel snapshot yazıcıları `secrets.json` yolunu asla alamaz.

## Node yazma zamanlaması ve kapanış

- `saveConfig()`: önceki zamanlayıcıyı iptal eder ve son çağrıdan 250 ms sonra config yazar.
- `saveState()`: bekleyen timer yoksa 1500 ms sonra state yazar; sonraki çağrılar aynı timer'ı sıfırlamaz.
- `flush()`: bekleyen state timer'ı varsa state'i hemen yazar, sonra config'i hemen yazar.
- Rust geçişi bu zamanlama farklarını korumadan Node yazıcısını devralmamalıdır.

## Cutover kapıları

1. Node/Rust JSON formatı, shallow merge, primary/backup recovery ve dosya izinleri karşılaştırılmalı.
2. Config ve state için bağımsız revision/dirty takibi uygulanmalı; eşzamanlı Node ve Rust yazımı yasaklanmalı.
3. Kapanışta Node `flush()` semantiği korunmalı.
4. `secrets.json` DPAPI yolu ayrı ve testli olmalı.
5. Her config/state mutasyon noktası Rust'a taşındıktan sonra eski Node yazıcısı ancak regresyon testleri geçerse devreden çıkarılmalı.
