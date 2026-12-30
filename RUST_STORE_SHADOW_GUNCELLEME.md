# Rust State/Config Shadow — Aşama 4

Bu dilim `server/store.js` davranışını Rust tarafında salt okunur olarak karakterize eder:

- `MASADECK_DATA` varsa o dizini, yoksa proje kökündeki `data/` dizinini kullanır.
- `config.json` ve `state.json` için önce birincil dosyayı, sonra `.bak` dosyasını dener.
- JSON nesnelerini Node `store.js` ile aynı şekilde üst düzeyde sığ birleştirir: `{ ...defaults, ...parsed }`.
- Varsayılan config sayfalarını ve varsayılan state alanlarını taşır.
- `secrets.json` dosyasını özellikle okumaz; DPAPI `protect`/`unprotect` sorumluluğu bu aşamada Node köprüsünde kalır.
- `/api/rust/store/health` yalnızca kaynak (`primary` / `backup` / `defaults`), okunan bayt ve üst düzey anahtar sayısını verir. Config, cihaz hash'i veya sır değerleri döndürmez.
- Bu aşamada Rust yazma yapmaz; Node.js tek yetkili yazıcıdır. `writes_enabled=false` bu yüzden bilinçli olarak sabittir.

Windows'ta proje kökünden:

```powershell
cargo test --manifest-path .\rust\Cargo.toml
cargo build --release --manifest-path .\rust\Cargo.toml
```

Gateway çalışırken ikinci bir PowerShell penceresinden:

```powershell
Invoke-RestMethod http://127.0.0.1:8789/api/rust/store/health | ConvertTo-Json -Depth 5
```

Beklenen kaynak `primary` veya `backup` olabilir. `defaults` görülürse Rust'ın baktığı `MASADECK_DATA` yolu ile Node'un kullandığı veri dizini karşılaştırılmalıdır. Bu dilim üretim API'sini değiştirmez ve mevcut Node dosyalarını silmez.
