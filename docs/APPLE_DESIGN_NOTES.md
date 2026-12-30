# MasaDeck Apple tasarım uyarlaması

Bu uyarlama SudewaJay/apple-design-skill içindeki Apple HIG + Liquid Glass yaklaşımını ve yüklenen Aduhax16 apple-style-ui skill'inin tipografi, 4pt grid, tek vurgu rengi, eşmerkezli köşe, erişilebilirlik ve kalite kontrol ilkelerini MasaDeck'in var olan yoğun widget paneline ve masaüstü düzenleyicisine uyarlar. Referans: `apple-design/SKILL.md`, `references/hig-foundations.md`, `references/hig-components.md` ve `references/code-implementation.md` (30 Aralık 2026 tarihinde erişilen depo sürümü).

Uygulama kararları:

- İçerik katmanı opak ve okunaklı kalır; gereksiz kart kenarlığı/gölgesi eklenmez. Cam malzeme yalnızca işlevsel kromda (düzenleyici araç çubuğu/sekme adası, yüzen durum bildirimi ve tam ekran düğmesi) kullanılır.
- Dark, `kagit` ve OLED tema kimlikleri korunur. `--ac` kullanıcı vurgu rengi olarak bırakılır.
- SF yazı tipleri dağıtıma eklenmez. Sistem yazı tipi yığını ve Inter geri dönüşü kullanılır.
- Etkileşimde ripple yerine kısa opacity/scale geri bildirimi uygulanır.
- Klavye odağı görünürdür; reduced motion ve reduced transparency ayarları gözetilir.
- İçerik widget'larına üst üste cam, ağır gölge veya dekoratif gradient eklenmez.

Bu bir görsel sistem uyarlamasıdır; tüm ekranların cihaz üstünde ve gerçek telefon boyutlarında görsel doğrulaması henüz yapılmış değildir.
