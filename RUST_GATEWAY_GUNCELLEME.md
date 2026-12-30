# MasaDeck Rust Gateway — güncelleme adımları

Bu paket yalnızca değişen Rust gateway dosyalarını ve başlatma/dokümantasyon dosyalarını içerir. `data/`, Android APK, mevcut Node kaynakları ve kişisel ayarlar paket içinde değildir; yerel klasörünüzdeki dosyalar korunur.

## Kurulum

1. Mevcut `masadeck-main` klasörünüzün yedeği bulunsun.
2. ZIP'i Windows Masaüstü'ne indirin.
3. PowerShell'de çalıştırın:

```powershell
Expand-Archive -LiteralPath "$env:USERPROFILE\Desktop\MasaDeck_Rust_Gateway_Asamasi.zip" -DestinationPath "$env:USERPROFILE\Desktop" -Force
```

4. Proje klasöründe doğrulayın:

```powershell
cd "$env:USERPROFILE\Desktop\masadeck-main"
cargo check
cargo test
cargo build --release
```

5. Derlemeler başarılıysa:

```powershell
.\baslat-rust.cmd
```

6. Tarayıcıdan `http://127.0.0.1:8789` adresini açın.

## Beklenen çalışma şekli

- Rust: 8789 — tarayıcıya bakan yerel ön kapı, statik dosya sunumu, HTTP stream proxy ve admin WebSocket tüneli.
- Node: 8787 — henüz Rust'a taşınmamış gerçek API, widget, operasyon ve medya işlevleri.
- Node HTTPS: 8788 — telefon TLS/eşleştirme ve telefon WebSocket kapısı.

`baslat-rust.cmd`, 8787'de MasaDeck API'si yoksa Node sunucusunu başlatır. Port başka bir uygulama tarafından kullanılıyorsa yanlış servise bağlanmamak için başlatmayı durdurur.

## Önemli sınır

Bu aşama tüm işlevleri Rust'a taşımış değildir ve iki süreç birlikte çalıştığı için RAM tasarrufu iddia etmez. Kazanım, HTTP gövdelerinin ve statik dosyaların Rust katmanında bütünüyle belleğe alınmadan aktarılması ve tarayıcı girişinin Rust'a geçirilmesidir. Sonraki aşama, proxy arkasındaki Node route gruplarını birer birer native Rust handler'larla değiştirmek ve davranış eşitliğini test etmektir.
