# MasaDeck Rust Store — zamanlama ve kapanış eşitliği

Bu dilim, `server/store.js` içindeki kaydetme zamanlamasını Rust Store'a taşır. Canlı API/Widget mutasyonları hâlâ Node.js'te kaldığından Rust yazma metotları üretim yollarına bağlanmamıştır.

## Node davranışıyla eşlenen zamanlama

- `saveConfig`: her çağrıda 250 ms'lik süre sıfırlanır; yalnızca en son tam snapshot yazılır.
- `saveState`: ilk çağrıda 1500 ms'lik süre başlar; sonraki çağrılar süreyi ertelemez, yalnızca kaydedilecek snapshot'ı günceller.
- `flush`: bekleyen state varsa önce state'i yazar; config'i her zaman ikinci sırada yazar. İki zamanlayıcı da iptal edilir ve daha sonra çalışan timer eski snapshot'ı geri yazamaz.
- Tüm fiziksel yazmalar tek `write_lock` üzerinden sıralanır.

## Ek veri koruması

Ana JSON dosyası bozuksa Store `.bak` dosyasından kurtarır. Sonraki kayıt sırasında bozuk primary içeriği geçerli `.bak` dosyasının üzerine kopyalanmaz; böylece son sağlam yedek korunur.

## Format

Rust JSON serializer tek boşluk girinti kullanır ve sondaki newline'ı eklemez. JSON nesne anahtarlarının sırası serde_json yapılandırmasına göre farklı olabilir; JSON alanlarının anlamsal içeriği değişmez.

## Güvenlik ve geçiş sınırı

- `secrets.json` okunmaz/yazılmaz; DPAPI Node köprüsünde kalır.
- `writes_enabled=false` kalır.
- Node.js mevcut uygulamada tek üretim yazıcısı olmaya devam eder.
- Bu metotlar zamanlama/yazma primitifleridir; canlı config/state mutation handler'ları bu aşamada taşınmış değildir.

## Testler

Bu paket 13 Store testi içerir: önceki 8 Store testi, yedek koruma, JSON formatı, config debounce, state debounce ve flush testleri. Projedeki diğer 15 Rust testiyle birlikte hedef toplam 28 testtir.
