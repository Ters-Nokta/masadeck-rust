# Rust WebSocket Guard güncellemesi

Bu yama, gerçek Windows testinde Rust -> Node -> Rust çift yönlü WebSocket tünelinin çalıştığı doğrulandıktan sonra sınır kontrollerini Rust ön kapısına ekler.

## Değişiklikler

- Oturum başına 1 saniyelik pencerede en fazla 200 metin/ikili veri mesajı geçirilir. Fazlası düşürülür; Node hub'ın kendi kontrolü de korunur.
- `{"t":"sub","ids":[...]}` içindeki liste 80 kimlikle sınırlandırılır. İlk 80 öğenin değerleri değiştirilmez; mevcut Node hub String dönüşümünü ve yetki kontrolünü yapmaya devam eder.
- WebSocket close frame code/reason iki yönde korunur. Özellikle Node cihaz kaldırma için kullandığı 4001 kodu artık Rust proxy'sinde `Close(None)` olarak kaybolmaz.
- Binary, ping ve pong çerçeveleri aynen aktarılır.
- Kullanılmayan `FromStr` importu kaldırılır.

## Uygulama

1. Rust Gateway'in çalıştığı pencerede `Ctrl+C` ile yalnızca Rust sürecini durdurun. Node.js 8787 penceresini açık bırakın.
2. Bu ZIP'i MasaDeck proje köküne (`masadeck-main`) çıkarın.
3. Proje kökünde çalıştırın:

```powershell
cargo test --manifest-path .\rust\Cargo.toml
cargo build --release --manifest-path .\rust\Cargo.toml
```

4. Derleme ve testler geçerse Rust Gateway'i başlatın:

```powershell
$env:RUST_LOG = "debug"
.\target\release\masadeck-rust.exe
```

Node işlevleri bu sürümde hâlâ Node tarafından yürütülür. Bu yamadan sonra da Android TLS/eşleştirme ve bütün widget operation'larının Rust'a taşındığı iddia edilmez.
