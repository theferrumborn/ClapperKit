# Senaryodan çizilebilir sahneye

Bir bölümü tasarlarken önce sahnenin sonunda kimin ne öğrendiğini, kaybettiğini veya yapmaya karar verdiğini yaz. Sahneyi taslaktan çıkarıp sonraki sahnenin hâlâ aynı şekilde işleyip işlemediğine bak. Olay örgüsünü ve karakter hakkında edindiğimiz bilgiyi ayrı değerlendir. Bu çalışma John August'un sahne eleme sorusunu ve Pixar'ın karakterin isteği, ihtiyacı ve engeli üzerine dersini uyarlar. [John August](https://johnaugust.com/wp-content/uploads/2014/06/how-to-write-a-scene.pdf) · [Pixar in a Box](https://www.khanacademy.org/computing/pixar/storytelling)

Çizim tarifinde karakterin kalıcı özellikleri ile plana özgü oyunculuğu ayrı yaz. Önden ve profilden ayırt edilebilen iki biçim seç. Bir duygunun okunması için ilk olarak bakış, omuz ve elin ne yaptığını tarif et. Bu yaklaşım, Baoyu'nun karakter referansı ile panel tarifini ayırmasından ve Blender Studio'nun farklı açılarda korunan ana biçim örneklerinden yararlanır. RustVideo'da karakter referansı mevcut rig, çizim veya model sayfası olabilir. [Baoyu Comic](https://github.com/JimLiu/baoyu-skills/tree/main/skills/baoyu-comic) · [Sprite Fright tasarım çalışması](https://studio.blender.org/blog/sprite-fright-the-illusion-of-simplicity/)

## Örnek istem

> RustVideo için Türkçe, dikey 2D bir kısa dizi sahnesi yaz. Bu aşamada okunabilir senaryo ve üç planlık storyboard teslim et. Süre hedefi 20–25 saniye.
>
> Gece terzi dükkânında çırağın söktüğü ceket astarından eski bir çocuk boy ölçüsü çıkıyor. Müşteri ceketi hemen daralttırmak istiyor. Çırak izleri korumak istiyor. Müşterinin bu izleri önceden bilip bilmediğini seyirci henüz bilmiyor.
>
> Çırağın yana düşen tek parça perçemi ve bir manşetinin iki kez kıvrılmış olması üç planda da tanınsın. İlk planda müşterinin eli ile astardaki işaret aynı kadraja girsin. İkinci planda çırak makası kapatsın. Son plandaki müşteri tepkisini sen bul. Söylenecek en fazla iki kısa replik var. Oyunculuk ve ses talimatlarını repliklerin dışında tut.
>
> Önce sahneyi yaz. Ardından her plan için başlangıç ve bitiş görüntüsünü, seyircinin hangi ayrıntıyı fark edeceğini ve kesme gerekçesini ver. Dikey kadrajda alt yazı varken astardaki işaret ve makas görünür kalsın. Son olarak sahne çıkarılırsa sonraki bölümde anlamını yitirecek tek davranışı belirt.

Örnek bir oyunculuk çıktısı: “Müşteri makası kendine çeker. Astardaki en kısa çizgiye başparmağını yatırır. ‘Bu kadar küçük müymüş?’” Bu yorum, müşterinin izi tanıdığını açığa çıkarır. Sır sonraki bölüme kalacaksa aynı son bakışı yanlışlıkla yeniden kullanma.

İkinci denemede tek kararı değiştir. Örneğin müşterinin izi tanıdığını gizlemesini iste ve diğer iki planı koru. İki taslağı okuyan kişiye “Müşterinin hangi hareketinden ne anladın?” diye sor. Yazarın niyetini cevaptan önce gösterme. Açık teslim biçimi ve örnek kullanımı için [Anthropic prompting guide](https://docs.anthropic.com/en/docs/build-with-claude/prompt-engineering/prompt-templates-and-variables), gerçek kullanıcı istemleriyle karşılaştırma için [skill-creator](https://github.com/anthropics/skills/tree/main/skills/skill-creator).
