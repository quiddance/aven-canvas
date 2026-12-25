use super::{Error, Format};
use flate2::{Compression, write::ZlibEncoder};
use std::io::{self, Write};

pub(super) fn encode(format: Format, [w, h]: [u16; 2], rgba: &[u8]) -> Result<Vec<u8>, Error> {
    if rgba.len() != usize::from(w) * usize::from(h) * 4 {
        return Err(Error::Encoding);
    }
    match format {
        Format::Png => {
            let mut bytes = vec![];
            let mut png = png::Encoder::new(&mut bytes, w.into(), h.into());
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            png.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            let mut writer = png.write_header().map_err(|_| Error::Encoding)?;
            writer.write_image_data(rgba).map_err(|_| Error::Encoding)?;
            writer.finish().map_err(|_| Error::Encoding)?;
            Ok(bytes)
        }
        Format::Pdf => pdf(w, h, rgba).map_err(|_| Error::Encoding),
    }
}

// One opaque, lossless RGB image on one page. No text interpolation, external
// links, annotations or metadata from the document enter the PDF syntax.
fn pdf(w: u16, h: u16, rgba: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut rgb = Vec::with_capacity(usize::from(w) * 3);
    for row in rgba.chunks_exact(usize::from(w) * 4) {
        rgb.clear();
        for pixel in row.chunks_exact(4) {
            rgb.extend_from_slice(&pixel[..3]);
        }
        encoder.write_all(&rgb)?;
    }
    let image = encoder.finish()?;
    let (pw, ph) = (f64::from(w) / 2., f64::from(h) / 2.);
    let draw = format!("q\n{pw} 0 0 {ph} 0 0 cm\n/Folio Do\nQ\n");
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![];
    for (dict, stream) in [
        (" /Type /Catalog /Pages 2 0 R".to_owned(), None),
        (" /Type /Pages /Kids [3 0 R] /Count 1".to_owned(), None),
        (
            format!(
                " /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /XObject << /Folio 4 0 R >> >> /Contents 5 0 R"
            ),
            None,
        ),
        (
            format!(
                " /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode"
            ),
            Some(image.as_slice()),
        ),
        (String::new(), Some(draw.as_bytes())),
    ] {
        offsets.push(out.len());
        write!(out, "{} 0 obj\n<<{dict}", offsets.len())?;
        if let Some(data) = stream {
            write!(out, " /Length {} >>\nstream\n", data.len())?;
            out.extend_from_slice(data);
            writeln!(out, "\nendstream")?;
        } else {
            writeln!(out, " >>")?;
        }
        writeln!(out, "endobj")?;
    }
    let xref = out.len();
    let count = offsets.len() + 1;
    writeln!(out, "xref\n0 {count}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    writeln!(
        out,
        "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    Ok(out)
}
