//! Turkish and English texts, chosen by the Windows display language.

use crate::error::ViewerError;
use std::sync::OnceLock;
use windows::Win32::Globalization::GetUserDefaultUILanguage;

macro_rules! texts {
    ($($name:ident: $tr:literal, $en:literal;)*) => {
        pub struct Texts { $(pub $name: &'static str,)* }
        const TURKISH: Texts = Texts { $($name: $tr,)* };
        const ENGLISH: Texts = Texts { $($name: $en,)* };
    };
}

texts! {
    empty: "Fotoğraf açmak için buraya sürükleyin veya Ctrl+O tuşlarına basın", "Drop a photo here or press Ctrl+O to open one";
    loading: "Yükleniyor…", "Loading…";
    open: "Aç…", "Open…";
    previous: "Önceki", "Previous";
    next: "Sonraki", "Next";
    rotate_left: "Sola döndür", "Rotate left";
    rotate_right: "Sağa döndür", "Rotate right";
    crop: "Kırp", "Crop";
    resize: "Yeniden boyutlandır…", "Resize…";
    convert: "Biçim dönüştür…", "Convert format…";
    slideshow: "Slayt gösterisi", "Slideshow";
    fullscreen: "Tam ekran", "Full screen";
    save_copy: "Kopya olarak kaydet…", "Save a copy…";
    overwrite: "Orijinalin üzerine yaz…", "Overwrite the original…";
    undo: "Geri al", "Undo";
    delete: "Sil", "Delete";
    actual_size: "Gerçek boyut", "Actual size";
    fit: "Pencereye sığdır", "Fit to window";
    apply: "Uygula", "Apply";
    cancel: "İptal", "Cancel";
    ratio_free: "Serbest", "Free";
    ratio: "Kırpma oranı", "Crop ratio";
    more: "Menü", "Menu";
    interval: "Slayt süresi", "Slide duration";
    seconds: "saniye", "seconds";
    make_default: "Varsayılan uygulama yap…", "Make default app…";
    remove_default: "Windows kaydını kaldır", "Remove Windows registration";
    registered: "Program Windows'a tanıtıldı. Açılan ayar sayfasında fotoğraf türleri için UMT Image Viewer'ı seçin.\n\nProgram dosyasını sonradan taşırsanız bu işlemi tekrarlayın.", "The app is now registered with Windows. Choose UMT Image Viewer for your photo types on the settings page that opens.\n\nIf you move the program file later, repeat this step.";
    unregistered: "Windows kaydı kaldırıldı", "Windows registration removed";
    register_failed: "Windows kaydı değiştirilemedi.", "The Windows registration could not be changed.";
    ask_save: "Bu fotoğraftaki değişiklikler kaydedilsin mi?", "Save the changes to this photo?";
    ask_overwrite: "Orijinal dosyanın üzerine yazılacak. Bu işlem geri alınamaz.\n\nDevam edilsin mi?", "The original file will be overwritten. This cannot be undone.\n\nContinue?";
    ask_delete: "Bu dosya Geri Dönüşüm Kutusu'na taşınsın mı?", "Move this file to the Recycle Bin?";
    saving: "Kaydediliyor…", "Saving…";
    saved: "Kaydedildi", "Saved";
    edited_suffix: "düzenlendi", "edited";
    quality: "JPEG kalitesi:", "JPEG quality:";
    remove_details: "Konum ve çekim bilgilerini kaldır", "Remove location and camera details";
    pictures: "Resimler", "Pictures";
    width: "Genişlik (piksel):", "Width (pixels):";
    height: "Yükseklik (piksel):", "Height (pixels):";
    percent: "Yüzde:", "Percent:";
    keep_ratio: "En boy oranını koru", "Keep proportions";
    ok: "Tamam", "OK";
    bad_size: "Geçerli bir boyut girin. Resim en fazla 256 megapiksel olabilir.", "Enter a valid size. A picture can have at most 256 megapixels.";
    cannot_overwrite: "Bu biçimin üzerine yazılamaz. Kopya olarak kaydedin.", "This format cannot be overwritten. Save a copy instead.";
    not_found: "Dosya bulunamadı.", "The file was not found.";
    access_denied: "Bu dosyaya veya klasöre erişim izniniz yok.", "You do not have permission to access this file or folder.";
    locked: "Dosya başka bir program tarafından kullanılıyor.", "The file is in use by another program.";
    missing_codec: "Bu biçimi açmak için bir Windows eklentisi gerekiyor.\nMicrosoft Store'dan \"HEIF Image Extensions\", \"AV1 Video Extension\" veya \"WebP Image Extensions\" kurun.", "Windows needs an extension to open this format.\nInstall \"HEIF Image Extensions\", \"AV1 Video Extension\" or \"WebP Image Extensions\" from the Microsoft Store.";
    unsupported: "Bu dosya biçimi desteklenmiyor.", "This file format is not supported.";
    corrupt: "Dosya bozuk olduğu için açılamadı.", "The file is damaged and could not be opened.";
    too_large: "Resim çok büyük.", "The picture is too large.";
    out_of_memory: "Bu işlem için yeterli bellek yok.", "There is not enough memory for this.";
    disk_full: "Diskte yeterli yer yok.", "The disk is full.";
    invalid_edit: "Bu düzenleme resme uygulanamıyor.", "This edit cannot be applied to the picture.";
    multi_page: "Bu dosyada birden fazla sayfa var ve üzerine yazmak diğer sayfaları silerdi. Kopya olarak kaydedin.", "This file has several pages and overwriting it would remove the others. Save a copy instead.";
    system: "Windows bir hata bildirdi:", "Windows reported an error:";
}

pub fn t() -> &'static Texts {
    static TEXTS: OnceLock<&Texts> = OnceLock::new();
    TEXTS.get_or_init(|| {
        const TURKISH_ID: u16 = 0x1F;
        // SAFETY: takes no arguments and cannot fail.
        let language = unsafe { GetUserDefaultUILanguage() };
        if language & 0x3FF == TURKISH_ID {
            &TURKISH
        } else {
            &ENGLISH
        }
    })
}

pub fn describe(error: &ViewerError) -> String {
    let t = t();
    match error {
        ViewerError::NotFound => t.not_found,
        ViewerError::AccessDenied => t.access_denied,
        ViewerError::Locked => t.locked,
        ViewerError::MissingCodec => t.missing_codec,
        ViewerError::Unsupported => t.unsupported,
        ViewerError::Corrupt => t.corrupt,
        ViewerError::TooLarge => t.too_large,
        ViewerError::OutOfMemory => t.out_of_memory,
        ViewerError::DiskFull => t.disk_full,
        ViewerError::InvalidEdit => t.invalid_edit,
        ViewerError::MultiPage => t.multi_page,
        ViewerError::System(code) => return format!("{} 0x{code:08X}", t.system),
    }
    .to_owned()
}
