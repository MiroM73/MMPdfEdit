//! The Snapshot tool (#115): the dragged area of a page is rendered by the PDF worker in bands (as
//! for Export to images, marked with `SNAPSHOT_REVISION` so that the viewer ignores them), put
//! together and given to the system clipboard as a picture. The last picture can be saved as a
//! PNG file (written by a thread of its own). The geometry is in `tools/snapshot.rs`.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::*;
use crate::export::{Format, PageImage};
use crate::pageview::PageTransform;
use crate::pdf::dark::Dark;
use crate::pdf::service::Priority;
use crate::pdf::text::TextRect;
use crate::pdf::{Bitmap, RenderSpec, Tile};
use crate::tools::snapshot::{self, Plan};

/// Marks the renders of a snapshot (like `EXPORT_REVISION`).
pub(in crate::app) const SNAPSHOT_REVISION: u32 = u32::MAX - 4;

/// A snapshot being rendered.
struct Job {
    doc: DocId,
    page: usize,
    /// The picture is of the page as it is seen: turned with the view (#113).
    turn: Turn,
    plan: Plan,
    /// The bands of the area, and the one asked for now.
    bands: Vec<Tile>,
    next: usize,
    image: PageImage,
}

impl Job {
    fn spec(&self) -> Option<RenderSpec> {
        Some(RenderSpec {
            doc: self.doc,
            page: self.page,
            width: self.plan.page.0,
            height: self.plan.page.1,
            tile: *self.bands.get(self.next)?,
            dark: Dark::Off,
            revision: SNAPSHOT_REVISION,
            turn: self.turn,
        })
    }
}

#[derive(Default)]
pub(in crate::app) struct SnapshotState {
    job: Option<Job>,
    /// The last picture, for *Save as PNG…*.
    last: Option<Arc<PageImage>>,
    /// A PNG being written: the answer (the path or the error).
    writing: Option<Receiver<Result<PathBuf, String>>>,
}

impl App {
    /// A rectangle was dragged with the Snapshot tool.
    pub(in crate::app) fn snapshot_drawn(
        &mut self,
        ctx: &egui::Context,
        page: usize,
        rect: TextRect,
    ) {
        if self.snapshot.job.is_some() {
            self.info(t!("snapshot.busy"));
            return;
        }
        let Some((doc, upright)) = self.doc().and_then(|d| Some((d.id, *d.pages.get(page)?)))
        else {
            return;
        };
        // What is seen is copied: in a turned view (#113) the area and the page turned with it.
        let turn = self.view_turn();
        let size = turn.turned(upright);
        let seen = PageTransform::new(upright, turn, 1.0, egui::Pos2::ZERO).rect_to_screen(&rect);
        let rect = TextRect {
            x0: seen.min.x,
            y0: seen.min.y,
            x1: seen.max.x,
            y1: seen.max.y,
        };
        let Some(plan) = snapshot::plan(
            size.width,
            size.height,
            rect,
            self.cfg.snapshot_dpi,
            snapshot::MAX_PIXELS,
        ) else {
            return;
        };
        let job = Job {
            doc,
            page,
            turn,
            plan,
            bands: snapshot::bands(plan.tile, snapshot::STRIP_PIXELS),
            next: 0,
            image: PageImage::new(plan.tile.w, plan.tile.h),
        };
        if let Some(spec) = job.spec() {
            self.pdf.render(spec, Priority::High);
        }
        self.snapshot.job = Some(job);
        ctx.request_repaint();
    }

    /// A band of the snapshot arrived; the next one is asked for, or the picture is finished.
    pub(in crate::app) fn snapshot_tile(
        &mut self,
        ctx: &egui::Context,
        spec: RenderSpec,
        result: Result<Bitmap, PdfError>,
    ) {
        let Some(job) = self.snapshot.job.as_mut() else {
            return;
        };
        if job.spec() != Some(spec) {
            return;
        }
        let bitmap = match result {
            Ok(bitmap) => bitmap,
            Err(e) => {
                self.snapshot.job = None;
                self.info(t!("snapshot.failed", error = format!("{e:?}")));
                return;
            }
        };
        // The band in the coordinates of the picture.
        let area = job.plan.tile;
        let band = spec.tile;
        job.image.put(
            Tile {
                x: band.x - area.x,
                y: band.y - area.y,
                ..band
            },
            &bitmap,
        );
        job.next += 1;
        if let Some(next) = job.spec() {
            self.pdf.render(next, Priority::High);
            return;
        }
        let Some(job) = self.snapshot.job.take() else {
            return;
        };
        let (width, height) = (job.plan.tile.w, job.plan.tile.h);
        let picture =
            egui::ColorImage::from_rgb([width as usize, height as usize], job.image.rgb());
        // Only the picture goes to the clipboard: the text and the picture are separate
        // clipboard writes, and the last one replaces the first.
        ctx.copy_image(picture);
        self.snapshot.last = Some(Arc::new(job.image));
        let message = if job.plan.lowered {
            t!(
                "snapshot.copied_lowered",
                width = width,
                height = height,
                dpi = job.plan.dpi
            )
        } else {
            t!("snapshot.copied", width = width, height = height)
        };
        self.info(message);
        ctx.request_repaint();
    }

    pub(in crate::app) fn set_snapshot_dpi(&mut self, dpi: u32) {
        if self.cfg.snapshot_dpi != dpi {
            self.cfg.snapshot_dpi = dpi;
            self.cfg_dirty = true;
        }
    }

    /// *Save as PNG…* of the Snapshot tool's menu: asks for the file, a thread writes it.
    pub(in crate::app) fn save_snapshot(&mut self) {
        let Some(image) = self.snapshot.last.clone() else {
            self.info(t!("snapshot.none"));
            return;
        };
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("snapshot.save_title"))
            .add_filter(t!("filter.png"), &["png"])
            .set_file_name("snapshot.png");
        if let Some(dir) = self.tabs.get(self.active).and_then(|t| t.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = crate::modal::save_file(dialog) else {
            return;
        };
        let (send, receive) = channel();
        self.snapshot.writing = Some(receive);
        std::thread::spawn(move || {
            let result = image
                .encode(Format::Png, 90)
                .map_err(|e| format!("{e:?}"))
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
                .map(|()| path);
            // The window is polled when it repaints; a lost answer only means the program ended.
            let _ = send.send(result);
        });
    }

    /// Polls the file being written.
    pub(in crate::app) fn snapshot_frame(&mut self, ctx: &egui::Context) {
        let Some(receive) = &self.snapshot.writing else {
            return;
        };
        match receive.try_recv() {
            Ok(Ok(path)) => self.info(t!("snapshot.saved", path = path.display())),
            Ok(Err(error)) => self.info(t!("snapshot.save_failed", error = error)),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => {}
        }
        self.snapshot.writing = None;
    }
}
