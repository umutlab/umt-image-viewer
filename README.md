# UMT Image Viewer

[Türkçe](#türkçe) · [English](#english)

![UMT Image Viewer](res/screenshot.png)

## Türkçe

Windows için küçük ve hızlı bir fotoğraf görüntüleyici. Rust ile yazıldı; kurulum gerektirmez, internete bağlanmaz, arka planda çalışmaz.

### Hız

12 megapiksellik bir JPEG'in, programı başlatmadan fotoğrafın ekranda görünmesine kadar geçen süresi (ortanca):

| | UMT Image Viewer | Windows Fotoğraflar |
| --- | --- | --- |
| Program kapalıyken | **0,11 sn** | 1,1 sn |
| Arka planda çalışırken | arka planda çalışmaz | 0,95 sn |
| Özel bellek | 86 MB | 102–165 MB |

Tek bir bilgisayarda (Ryzen 5 5500, RTX 3050, Windows 11) ekran pikselleri izlenerek ölçüldü: bu program 40, Fotoğraflar 6 + 6 açılış. Bu programın süreleri 78–233 ms, Fotoğraflar'ınkiler 746–1640 ms arasındaydı. Dosya diskte önbellekteydi; başka bilgisayarlarda sonuç değişir.

### İndirme

[Son sürümden](https://github.com/umutlab/umt-image-viewer/releases/latest) `umt-image-viewer.exe` dosyasını indirip çalıştırın. Windows 10 veya 11 (64 bit) gerekir.

Program dijital olarak imzalı değildir. Bu yüzden ilk açılışta Windows SmartScreen uyarı gösterebilir: **Ek bilgi → Yine de çalıştır**. İndirdiğiniz dosyayı yanındaki `.sha256` dosyasıyla karşılaştırabilirsiniz:

```powershell
Get-FileHash .\umt-image-viewer.exe
```

Fotoğrafları çift tıklayarak bu programla açmak için programda sağ tıklayıp **Varsayılan uygulama yap…** seçeneğini kullanın. Bu seçeneği kullanmadığınız sürece kayıt defterine hiçbir şey yazılmaz.

### Özellikler

- Kırpma (serbest, 1:1, 4:3, 16:9), döndürme, yeniden boyutlandırma, geri alma
- JPEG, PNG, BMP ve TIFF olarak kaydetme ve dönüştürme
- Slayt gösterisi, tam ekran, yakınlaştırma
- Klasördeki fotoğraflar arasında gezinme, Geri Dönüşüm Kutusu'na silme
- Kaydetme varsayılan olarak kopya oluşturur; orijinalin üzerine yazmak ayrı bir seçenektir ve onay ister
- Tarih, kamera ve **konum** bilgisi JPEG ve TIFF kopyalarda korunur; paylaşmadan önce silmek için kaydetme penceresindeki "Konum ve çekim bilgilerini kaldır" kutusunu işaretleyin

Açabildiği biçimler: JPEG, PNG, BMP, GIF (ilk kare), TIFF, ICO. WebP, HEIC ve AVIF için Microsoft Store'daki ilgili görüntü uzantısının Windows'ta kurulu olması gerekir.

### Kısayollar

| Tuş | İşlev |
| --- | --- |
| ← → / Boşluk | Önceki / sonraki fotoğraf |
| Home / End | İlk / son fotoğraf |
| Fare tekerleği, + − | Yakınlaştır, uzaklaştır |
| 0 / 1 | Pencereye sığdır / gerçek boyut |
| R / Shift+R | Sağa / sola döndür |
| C | Kırp (Enter uygular, Esc iptal eder) |
| E | Yeniden boyutlandır |
| T | Biçim dönüştür |
| Ctrl+Z | Geri al |
| Ctrl+S / Ctrl+Shift+S | Kopya kaydet / orijinalin üzerine yaz |
| Delete | Geri Dönüşüm Kutusu'na gönder |
| F5 / F11 | Slayt gösterisi / tam ekran |
| Ctrl+O | Dosya aç |

## English

A small, fast photo viewer for Windows, written in Rust. No installer, no network access, nothing left running in the background. The interface is Turkish on Turkish Windows and English everywhere else.

### Speed

Time from starting the program until a 12-megapixel JPEG is visible on screen (median):

| | UMT Image Viewer | Windows Photos |
| --- | --- | --- |
| Program not running | **0.11 s** | 1.1 s |
| Kept alive in the background | never stays running | 0.95 s |
| Private memory | 86 MB | 102–165 MB |

Measured by watching screen pixels on one computer (Ryzen 5 5500, RTX 3050, Windows 11): 40 launches of this program and 6 + 6 of Photos. Launches took 78–233 ms here and 746–1640 ms for Photos. The file was already in the disk cache; other computers will differ.

### Download

Get `umt-image-viewer.exe` from the [latest release](https://github.com/umutlab/umt-image-viewer/releases/latest) and run it. It needs 64-bit Windows 10 or 11.

The program is not code-signed, so Windows SmartScreen may warn the first time: **More info → Run anyway**. You can compare the download with the `.sha256` file next to it using `Get-FileHash`. Releases are built by GitHub Actions and carry a build attestation:

```powershell
gh attestation verify umt-image-viewer.exe --repo umutlab/umt-image-viewer
```

To open photos with a double-click, right-click inside the program and choose **Make default app…**. Nothing is written to the registry unless you do.

### Features

- Crop (free, 1:1, 4:3, 16:9), rotate, resize, undo
- Save and convert to JPEG, PNG, BMP and TIFF
- Slideshow, full screen, zoom
- Browse the folder, delete to the Recycle Bin
- Saving makes a copy by default; overwriting the original is a separate command and asks first
- Date, camera and **location** details are kept in JPEG and TIFF copies; tick "Remove location and camera details" in the save window before sharing

Opens JPEG, PNG, BMP, GIF (first frame), TIFF and ICO. WebP, HEIC and AVIF need the matching image extension from the Microsoft Store.

Shortcuts are in the table above: arrows browse, `R` rotates, `C` crops, `E` resizes, `T` converts, `Ctrl+Z` undoes, `Ctrl+S` saves a copy, `Ctrl+Shift+S` overwrites, `F5` starts the slideshow, `F11` is full screen.

### Build

```powershell
cargo build --release
```

Needs a current stable Rust with the MSVC toolchain and the Windows SDK.

## Licence

[MIT](LICENSE)
