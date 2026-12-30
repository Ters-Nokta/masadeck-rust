# MasaDeck Rust State/Config — Atomik yazma çekirdeği

Bu aşama, `server/store.js` içindeki JSON kayıt davranışının Rust karşılığını hazırlıyor. Mevcut Node yazıcısı henüz devreden çıkarılmıyor.

## Eklenenler

- `Store::save_config_snapshot` ve `Store::save_state_snapshot` kontrollü yazma primitifleri.
- `Store::flush_loaded_snapshots` iki gölge snapshot'ı sıralı kaydeder; hâlâ canlı kapanış akışına bağlanmamıştır.
- JSON çıktısı `JSON.stringify(value, null, 1)` ile aynı tek-boşluk girintisini kullanır.
- Temp dosyası aynı dizinde `create_new` ile açılır, tüm baytlar yazılır ve `sync_all` yapılır.
- Önce mevcut ana dosyanın baytlarından `.bak` güncellenir; ardından temp dosyası ana dosyanın yerine geçirilir.
- Unix'te aynı dosya sistemi `rename`; Windows'ta `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)` kullanılır.
- Store yazımları `Mutex` ile seri hâle getirilir; `secrets.json` hiçbir yazıcı metoduna dahil değildir.
- Unix temp dosyası modu `0600`; Windows'ta klasör ACL mirası korunur.

## Bilinçli sınırlar

- `/api/rust/store/health` hâlâ `writes_enabled: false` döndürür.
- Canlı Node `saveConfig`, `saveState`, `flush` ve DPAPI `setSecret` çağrıları değiştirilmemiştir.
- Rust yazıcıları bu aşamada üretim route'una veya WebSocket `op` mesajlarına bağlanmamıştır.
- Node/Rust aynı anda aynı dosyaya yazdırılmaz. Canlı yazıcı devri için sonraki aşamada revizyon/çakışma kontrolü ve Windows uygulama testleri gereklidir.

## Uygulama

1. Yalnızca Rust Gateway'i `Ctrl+C` ile durdurun. Node.js'i durdurmayın.
2. ZIP'i Masaüstüne çıkarıp mevcut `masadeck-main` ile birleştirin.
3. Proje kökünde:

```powershell
cargo clean -p masadeck-rust --manifest-path .\rust\Cargo.toml
cargo test --manifest-path .\rust\Cargo.toml
cargo build --release --manifest-path .\rust\Cargo.toml
```

4. Test sayısının 23, başarısız test sayısının 0 olduğunu doğrulayın.
5. Yalnızca derleme başarılıysa Rust Gateway'i yeniden başlatın.

Bu geliştirme Linux/başka ortamda derlenmiş olarak sunulmuyor. Windows'ta Rust testlerinin ve Release derlemesinin sonucu, özellikle `MoveFileExW` yolunun gerçek doğrulaması olacaktır.
