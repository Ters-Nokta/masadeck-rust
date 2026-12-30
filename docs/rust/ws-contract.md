# WebSocket uyumluluk sözleşmesi

Kaynak: `server/ws.js`, `server/hub.js`, `server/index.js`.

- Yol: `/ws`.
- RFC 6455; maskeli istemci çerçeveleri, metin/ikili, ping/pong ve parçalı mesajlar.
- Birleştirilmiş mesaj üst sınırı: 256 KiB.
- Oturum başına gelen veri mesajı sınırı: saniyede 200.
- Widget aboneliği: en fazla 80 kimlik.
- İkili ses yükü: 4 bayt little-endian örnekleme hızı + PCM.
- Cihaz kaldırma close kodu: 4001.
- Gelen JSON tipleri: `sub`, `face`, `op`.
- Giden JSON tipleri: `layout`, `map`, `d`, `r`, `toast`, `rev`, `page`, `paired`.

## Rust uyumluluk sınırı

Rust yerel yönetici `/ws` bağlantısını Node hub'ına tüneller. Bu dilimde Rust katmanı ayrıca:

- 256 KiB çerçeve/mesaj sınırını Axum yükseltme katmanında uygular.
- İstemci başına saniyede 200 metin/ikili veri mesajından fazlasını Node'a iletmez.
- `sub` mesajındaki `ids` listesini ilk 80 öğeyle sınırlar; widget kimliği dönüşümü ve yetkilendirme Node hub'ında kalır.
- Metin, ikili, ping, pong ve close frame'lerini taşır; close code ve reason bilgisini dönüştürürken korur (4001 dahil).

Node hub hâlâ iş mantığının yetkili kaynağıdır: widget izinleri, operation allowlist, cihaz durumu, abonelik cevapları ve ses üretimi Node tarafındadır. Bu nedenle bu bir Rust WebSocket sınır/uyumluluk katmanıdır; native Rust widget hub'ı değildir.
