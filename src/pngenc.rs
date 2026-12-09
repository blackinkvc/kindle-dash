// 8-bit 灰度 PNG。
//
// Kindle 的 eips 只吃「color-type 0」的灰度位图，带 alpha 或调色板的一律花屏。
// 所以哪怕内部是 RGBA 光栅，落盘前也要转成裸灰度再编码。

pub fn encode_gray(w: u32, h: u32, gray: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = match enc.write_header() {
            Ok(w) => w,
            Err(_) => return Vec::new(),
        };
        let _ = writer.write_image_data(gray);
    }
    out
}
