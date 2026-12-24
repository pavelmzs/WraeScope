//! Временная проверка: чтение экрана, пауза, снова чтение экрана. `old` — как в 0.5.9, `new` — с исправлением.
#[cfg(not(windows))]
fn main() {}
#[cfg(windows)]
fn main() {
    use windows::core::{Result, HSTRING};
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::System::Com::CoIncrementMTAUsage;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    let a: Vec<String> = std::env::args().collect();
    let new = a[1] == "new";
    let read = move || -> Result<usize> {
        unsafe {
            if new {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| drop(CoIncrementMTAUsage()));
            } else {
                let _ = RoInitialize(RO_INIT_MULTITHREADED);
            }
        }
        let lang = Language::CreateLanguage(&HSTRING::from("en-US"))?;
        println!("  en-US: {}", OcrEngine::IsLanguageSupported(&lang)?);
        let w = DataWriter::new()?;
        w.WriteBytes(&vec![255u8; 400 * 400])?;
        let bmp = SoftwareBitmap::CreateCopyFromBuffer(&w.DetachBuffer()?, BitmapPixelFormat::Gray8, 400, 400)?;
        let e = OcrEngine::TryCreateFromLanguage(&lang)?;
        Ok(e.RecognizeAsync(&bmp)?.get()?.Lines()?.Size()? as usize)
    };
    for gap in std::iter::once("0").chain(a[2..].iter().map(|s| s.as_str())) {
        std::thread::sleep(std::time::Duration::from_secs(gap.parse().unwrap()));
        println!("пауза {gap} с, читаю");
        println!("  {:?}", std::thread::spawn(read).join().unwrap());
    }
    println!("цел");
}
