# Rust State Manager — ilk davranış dilimi

## Taşınan Node davranışları

Kaynak: `server/hub.js`.

- `notify`: `inbox` başına yeni kayıt ekleme; mesaj 500, başlık 80 karakter; liste 50 kayıt.
- `setPush`: değer + zaman + 60 örneklik sayısal geçmiş; en fazla 200 anahtar.
- `kv.set`: widget state'e sığ birleştirme; 20.000 JSON UTF-16 karakter üstünde widget anahtarını silip hata döndürme; Pomodoro `focus[YYYY-MM-DD]` sayacı.
- Ses profili kaydetme/silme: en fazla 8 kayıt.
- Prompter metnini `scripts[widgetId] = {t, base}` olarak kaydetme; metin 60.000 karakterle sınırlı.
- `inbox.clear`.

## Güvenlik sınırı

`StateManager::shadow()` varsayılandır: değişiklikler ayrı RAM snapshot'ında yapılır, hiçbir dosyaya yazmaz. `StateManager::canary_writer()` yalnızca izole test veri dizininde kullanılmalıdır; canlı `data` ile Node yazıcısı aynı anda aktifken kullanılması yasaktır. Canlı API/WebSocket rotaları bu dilimde değiştirilmedi. DPAPI, Windows API yetkileri ve clipboard erişimi Rust State Manager'a taşınmadı.

## Entegrasyon planı

Bir sonraki dilimde `AppState` içine `Arc<StateManager>` eklenip önce `GET /api/rust/state/health` ve salt-okunur snapshot endpoint'i sunulacak. Mutasyon endpoint'leri local-origin koruması ve canary data directory ile ayrıca test edilecek. UI ve Node `hub.js` yönlendirmesi, bütün op sözleşmesi taşınana kadar değişmeyecek.
