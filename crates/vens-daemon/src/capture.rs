#[cfg(kani)]
mod proofs;

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

use pdf_writer::{Content, Filter, Finish, Name, Rect, Ref};
use vens_core::{
    jpeg::{self, JpegError},
    scan::Side,
};
use vens_net::scan::PageSink;

const SCAN_DPI: f32 = 300.0;
const POINTS_PER_INCH: f32 = 72.0;
const IMAGE_NAME: Name<'_> = Name(b"Scan");
const IMAGE_LIMIT_MIB: usize = 256;
const IMAGE_LIMIT: usize = IMAGE_LIMIT_MIB * 1024 * 1024;
const PAGE_LIMIT: usize = 256;
const CATALOG: Ref = Ref::new(1);
const PAGE_TREE: Ref = Ref::new(2);
const FIRST_PAGE_OBJECT: usize = 3;
const OBJECTS_PER_PAGE: usize = 3;
const BITS_PER_COMPONENT: i32 = 8;
const GRAY_COMPONENTS: u8 = 1;
const RGB_COMPONENTS: u8 = 3;
const RANDOM_NAME_BYTES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    Image(JpegError),
    Dimensions,
    Color(u8),
    Limit,
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Image(error) => std::fmt::Display::fmt(error, output),
            Self::Dimensions => output.write_str("a page has zero width or height."),
            Self::Color(count) => write!(
                output,
                "the image has {count} components.\nButton capture supports grayscale and RGB images."
            ),
            Self::Limit => write!(
                output,
                "a button scan can contain up to {PAGE_LIMIT} sides and {IMAGE_LIMIT_MIB} MiB of image data.\nSplit the stack into smaller batches."
            ),
        }
    }
}

/// Gathers the corrected sides of a scan as individual pages without re-encoding their images.
pub struct Pdf {
    document: pdf_writer::Pdf,
    pages: Vec<Ref>,
    jpeg: Vec<u8>,
    image_bytes: usize,
    status: Result<(), CaptureError>,
}

impl Default for Pdf {
    fn default() -> Self {
        Self {
            document: pdf_writer::Pdf::new(),
            pages: Vec::new(),
            jpeg: Vec::new(),
            image_bytes: 0,
            status: Ok(()),
        }
    }
}

impl Pdf {
    /// Writes a finished PDF to the destination, then exposes it under its final name.
    ///
    /// # Errors
    ///
    /// Fails after a capture error, with an unfinished image or empty document, or when the filesystem can't publish the file.
    pub fn publish(mut self, folder: &Path) -> io::Result<PathBuf> {
        if self.status.is_err() || self.pages.is_empty() || !self.jpeg.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the scan didn't finish any document",
            ));
        }
        let count = i32::try_from(self.pages.len()).map_err(io::Error::other)?;
        self.document.catalog(CATALOG).pages(PAGE_TREE);
        self.document.pages(PAGE_TREE).kids(self.pages).count(count);
        let mut stage = tempfile::Builder::new()
            .prefix("scan-")
            .suffix(".part")
            .rand_bytes(RANDOM_NAME_BYTES)
            .tempfile_in(folder)?;
        stage.write_all(&self.document.finish())?;
        stage.as_file().sync_all()?;
        let destination = stage.path().with_extension("pdf");
        stage
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
        Ok(destination)
    }
}

fn image_total(pages: usize, stored: usize, incoming: usize) -> Result<usize, CaptureError> {
    if pages >= PAGE_LIMIT {
        return Err(CaptureError::Limit);
    }
    stored
        .checked_add(incoming)
        .filter(|total| *total <= IMAGE_LIMIT)
        .ok_or(CaptureError::Limit)
}

impl PageSink for Pdf {
    type Error = CaptureError;

    fn append(&mut self, _: u32, _: Side, data: &[u8]) -> Result<(), Self::Error> {
        self.status?;
        self.image_bytes = image_total(self.pages.len(), self.image_bytes, data.len())
            .inspect_err(|error| self.status = Err(*error))?;
        self.jpeg.extend_from_slice(data);
        Ok(())
    }

    fn finish(&mut self, _: u32, _: Side, lines: u16) -> Result<(), Self::Error> {
        self.status?;
        self.status = self.write_page(lines);
        self.status
    }
}

fn page_objects(index: usize) -> Result<[Ref; OBJECTS_PER_PAGE], CaptureError> {
    if index >= PAGE_LIMIT {
        return Err(CaptureError::Limit);
    }
    let base = index
        .checked_mul(OBJECTS_PER_PAGE)
        .and_then(|offset| FIRST_PAGE_OBJECT.checked_add(offset))
        .and_then(|id| i32::try_from(id).ok())
        .ok_or(CaptureError::Limit)?;
    Ok([
        Ref::new(base),
        Ref::new(base.saturating_add(1)),
        Ref::new(base.saturating_add(2)),
    ])
}

impl Pdf {
    fn write_page(&mut self, lines: u16) -> Result<(), CaptureError> {
        let [page_ref, image_ref, stream_ref] = page_objects(self.pages.len())?;
        let width = jpeg::frame_size(&self.jpeg)
            .map_err(CaptureError::Image)?
            .width;
        if width == 0 || lines == 0 {
            return Err(CaptureError::Dimensions);
        }
        jpeg::finish_page(&mut self.jpeg, lines).map_err(CaptureError::Image)?;
        let components = jpeg::components(&self.jpeg).map_err(CaptureError::Image)?;
        let mut image = self.document.image_xobject(image_ref, &self.jpeg);
        image.filter(Filter::DctDecode);
        image.width(i32::from(width));
        image.height(i32::from(lines));
        image.bits_per_component(BITS_PER_COMPONENT);
        match components {
            GRAY_COMPONENTS => image.color_space().device_gray(),
            RGB_COMPONENTS => image.color_space().device_rgb(),
            count => return Err(CaptureError::Color(count)),
        }
        image.finish();
        self.jpeg.clear();

        let w = f32::from(width) * (POINTS_PER_INCH / SCAN_DPI);
        let h = f32::from(lines) * (POINTS_PER_INCH / SCAN_DPI);
        let mut content = Content::new();
        content
            .transform([w, 0.0, 0.0, h, 0.0, 0.0])
            .x_object(IMAGE_NAME);
        self.document.stream(stream_ref, &content.finish());
        let mut page = self.document.page(page_ref);
        page.parent(PAGE_TREE);
        page.media_box(Rect::new(0.0, 0.0, w, h));
        page.contents(stream_ref);
        page.resources().x_objects().pair(IMAGE_NAME, image_ref);
        page.finish();
        self.pages.push(page_ref);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureError, image_total};

    #[test]
    fn the_byte_limit_is_inclusive_across_images() {
        let limit = 256 * 1024 * 1024;
        assert_eq!(image_total(255, limit - 1, 1), Ok(limit));
        for (stored, incoming) in [(limit, 1), (limit - 1, 2), (1, usize::MAX)] {
            assert_eq!(image_total(1, stored, incoming), Err(CaptureError::Limit));
        }
    }
}
