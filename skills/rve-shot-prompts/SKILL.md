---
name: rve-shot-prompts
description: Turn an existing scene or approved dialogue into detailed Turkish drawing, acting and camera prompts for editable RustVideo 2D shots. Use for ayrıntılı çizim promptu, plan plan prompt, karakter tarifini aç or a prompt revision for one shot.
---

# Bir sahneyi çizim ve oyunculuk istemlerine çevir

Kullanıcının dilinde, çizimi yapacak kişiye veya RustVideo ajanına doğrudan verilebilecek istemler teslim et. Bölüm fikri henüz sahneye dönüşmemişse önce [senaryo](../rve-screenwriting/SKILL.md) akışını kullan. Plan sırası ve kurgu süreleri gerekiyorsa [storyboard](../rve-storyboard/SKILL.md) ile çalış. Bu skill'in çıktısı yazılı çekim ve çizim talimatıdır.

1. **Metnin sınırını belirle.** Eldeki sahnede söylenen replikleri ve olay sırasını ayrı kaydet. Kullanıcı yalnızca çizimi veya oyunculuğu değiştiriyorsa replikleri kelimesi kelimesine koru. Yeni metin istenmişse karakterin karşısındakine nasıl hitap ettiğini ve neden o anda konuştuğunu belirle.
2. **Plana girecek varlıkları seç.** Mevcut projede karakterin, dekorun ve önemli eşyanın gerçek kimliklerini kullan. Yeni bir tasarımda silueti belirleyen iki biçim ve yakın planda okunacak bir detay tarif et. Aynı çekim dizisinde perçemin yönünü, çantanın omzunu veya tutan eli koru. Yeni bir mekân ya da zaman sıçramasında önceki planın ışığını ve eşyalarını taşımadan yeni başlangıç durumunu yaz.
3. **Her planı tek başına kullanılabilir yaz.** İlk cümlede kadrajı, karakteri ve mekân ilişkisini kur. Ardından ilk görülen pozdan son poza geçerken hangi gözün, elin veya nesnenin hareket ettiğini anlat. Kameranın sabit kalması gerekiyorsa yaz. Seyircinin kesmeden hemen önce ne öğrendiğini belirt. Yalnız planın gerektirdiği çizim ayrıntılarını ekle. Sesi ve altyazıyı çizimden ayrı satıra koy.
4. **Revizyonda kapsamı daralt.** Hangi planın değiştiğini, önceki plandan gelen kalıcı durumu ve sonraki planın beklediği son durumu çıkar. Yalnız o planın yeni istemini teslim et. Kıyafet, diyalog veya dekor değişikliği gerekiyorsa gerekçesini belirt.
5. **Son okumayı çizim üzerinden yap.** Sessiz hayal edildiğinde hareketin sebebi anlaşılabiliyor mu? Telefon boyutunda el, yüz ve olayın ipucu aynı yerde mi yığılıyor? Modelin kendi kendine bulması gereken estetik kararları serbest bırak. Kaynak sahnede bulunmayan sesi, konuşmayı veya hareketi yeni bir öneri olarak işaretle.

## Gerçek proje üstünde örnek

Kullanıcı: “Gece Nöbeti'nde görevlinin tepki planı için ayrıntılı prompt yaz. Çekmeceyi erken gösterme.”

> **Tepki planı · keeper.** Görevliyi tezgâhın ardında aynı üç çeyrek açıdan tut. Pencere sol omzunun gerisinde kalsın. Koyu saçın dış hattı ve açık yaka önceki çizimle aynı. Tekrar eden takırtıda baş hâlâ sabitken gözbebekleri sağa kayar. Kaş ve ağız aynı pozda kalır. Kamera bu küçük bakışın okunmasına yetecek kadar bekler. Bir sonraki planı görevlinin baktığı yöndeki açık çekmeceyle başlat.
>
> **Ses ve yazı.** İkinci takırtı, görevli kadrajdayken gelir. Replik yok. Türkçe ses altyazısı kullanılıyorsa “[Aynı takırtı.]” tezgâh hizasında kalır.
>
> **Düzenleme hedefi.** `keeper/gaze` içindeki yerel 46 ve 49. kareler bakışı belirler. `keeper/eyes` göz çizimini, `keeper/hair` silueti taşır. Çekmece `open` kompozisyonunda görünür.

Bu örneği [düzenlenebilir sahne](../../examples/archive-cut/night-register.json) ve [Türkçe altyazı](../../examples/archive-cut/night-register.tr.srt) ile kontrol edebilirsin. Yeni bir hikâyede kendi kadrajını ve katmanlarını seç.

Yüz, el, eşya veya dekor çiziminin kendisi istenirse [karakter çizimi](../rve-character-drawing/SKILL.md) akışına geç. Senaryodan görünür eylem çıkarırken [diyalog atölyesindeki](../rve-screenwriting/references/dialogue-workshop-tr.md) kilitli metin ve oyunculuk ayrımını uygula.
