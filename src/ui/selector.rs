use crate::ui::layer_shell::{configure_selector_window, find_monitor_for_output};
use gtk4::cairo;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use waylens_core::LogicalRect;
use waylens_wayland::CapturedFrame;

type DragCoords = (f64, f64, f64, f64);

/// Display a frozen-frame region selector and invoke `on_done` with the chosen logical rect (or `None` on cancel).
pub fn open_region_selector<F>(app: &gtk4::Application, frame: CapturedFrame, on_done: F)
where
    F: Fn(Option<LogicalRect>) + 'static,
{
    let window = gtk4::Window::builder()
        .application(app)
        .title("WayLens Region Selector")
        .decorated(false)
        .build();

    let target_monitor = find_monitor_for_output(&frame.output.name);
    configure_selector_window(&window, target_monitor.as_ref());

    let img_w = frame.image.width() as i32;
    let img_h = frame.image.height() as i32;
    let surface = match rgba_to_cairo_surface(&frame.image) {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "failed to create selector Cairo surface");
            on_done(None);
            return;
        }
    };

    let drag_state: Rc<RefCell<Option<DragCoords>>> = Rc::new(RefCell::new(None));
    let completed = Rc::new(RefCell::new(false));
    let on_done = Rc::new(on_done);

    let area = gtk4::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .focusable(true)
        .build();
    area.set_cursor_from_name(Some("crosshair"));

    let ds_draw = drag_state.clone();
    area.set_draw_func(move |_da, cr, width, height| {
        let fw = width as f64;
        let fh = height as f64;

        // Paint frozen screenshot once from pre-converted Cairo surface.
        cr.save().ok();
        let sx = fw / img_w.max(1) as f64;
        let sy = fh / img_h.max(1) as f64;
        cr.scale(sx, sy);
        let _ = cr.set_source_surface(&surface, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();

        let active_rect = ds_draw
            .borrow()
            .map(|(x1, y1, x2, y2)| LogicalRect::normalized(x1, y1, x2, y2))
            .filter(|r| r.width >= 2.0 && r.height >= 2.0);

        if let Some(rect) = active_rect {
            let rx = rect.x.clamp(0.0, fw);
            let ry = rect.y.clamp(0.0, fh);
            let rx2 = (rect.x + rect.width).clamp(rx, fw);
            let ry2 = (rect.y + rect.height).clamp(ry, fh);

            // Dim only the 4 surrounding bands so the selected box stays crisp without redrawing the image.
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
            if ry > 0.0 {
                cr.rectangle(0.0, 0.0, fw, ry);
            }
            if ry2 < fh {
                cr.rectangle(0.0, ry2, fw, fh - ry2);
            }
            if rx > 0.0 && ry2 > ry {
                cr.rectangle(0.0, ry, rx, ry2 - ry);
            }
            if rx2 < fw && ry2 > ry {
                cr.rectangle(rx2, ry, fw - rx2, ry2 - ry);
            }
            let _ = cr.fill();

            // Cyan selection border.
            cr.set_source_rgba(0.22, 0.74, 0.97, 0.95);
            cr.set_line_width(2.0);
            cr.rectangle(rx, ry, rx2 - rx, ry2 - ry);
            let _ = cr.stroke();

            // Size badge.
            let label = format!("{}×{}", (rx2 - rx).round() as i32, (ry2 - ry).round() as i32);
            cr.set_source_rgba(0.07, 0.09, 0.13, 0.85);
            cr.rectangle(rx, (ry - 24.0).max(4.0), 86.0, 20.0);
            let _ = cr.fill();
            cr.set_source_rgba(0.95, 0.98, 1.0, 1.0);
            cr.set_font_size(12.0);
            cr.move_to(rx + 6.0, (ry - 10.0).max(18.0));
            let _ = cr.show_text(&label);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
            cr.rectangle(0.0, 0.0, fw, fh);
            let _ = cr.fill();
        }
    });

    let drag = gtk4::GestureDrag::new();
    let ds_begin = drag_state.clone();
    let area_begin = area.clone();
    drag.connect_drag_begin(move |_, x, y| {
        *ds_begin.borrow_mut() = Some((x, y, x, y));
        area_begin.queue_draw();
    });

    let ds_upd = drag_state.clone();
    let area_upd = area.clone();
    drag.connect_drag_update(move |gesture, dx, dy| {
        if let Some((sx, sy)) = gesture.start_point() {
            *ds_upd.borrow_mut() = Some((sx, sy, sx + dx, sy + dy));
            area_upd.queue_draw();
        }
    });

    let ds_end = drag_state.clone();
    let win_end = window.clone();
    let done_end = completed.clone();
    let cb_end = on_done.clone();
    drag.connect_drag_end(move |gesture, dx, dy| {
        if *done_end.borrow() {
            return;
        }
        let rect = gesture
            .start_point()
            .map(|(sx, sy)| LogicalRect::normalized(sx, sy, sx + dx, sy + dy));
        *ds_end.borrow_mut() = None;
        if let Some(r) = rect
            && r.width >= 8.0
            && r.height >= 8.0
        {
            *done_end.borrow_mut() = true;
            win_end.close();
            cb_end(Some(r));
        }
    });
    area.add_controller(drag);

    let key_ctrl = gtk4::EventControllerKey::new();
    let win_esc = window.clone();
    let done_esc = completed.clone();
    let cb_esc = on_done.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape && !*done_esc.borrow() {
            *done_esc.borrow_mut() = true;
            win_esc.close();
            cb_esc(None);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(key_ctrl);

    window.set_child(Some(&area));
    window.present();
    area.grab_focus();
}

fn rgba_to_cairo_surface(img: &image::RgbaImage) -> Result<cairo::ImageSurface, cairo::Error> {
    let w = img.width();
    let h = img.height();
    let stride = cairo::Format::ARgb32.stride_for_width(w)?;
    let mut bgra = vec![0u8; (stride as usize) * (h as usize)];
    let row_bytes = (w as usize) * 4;
    for (y, src_row) in img.as_raw().chunks_exact(row_bytes).enumerate() {
        let dst_row = &mut bgra[y * stride as usize..y * stride as usize + row_bytes];
        for (s, d) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            let a = s[3];
            if a == 255 {
                *d = [s[2], s[1], s[0], 255];
            } else {
                let af = a as u16;
                *d = [
                    ((s[2] as u16 * af) / 255) as u8,
                    ((s[1] as u16 * af) / 255) as u8,
                    ((s[0] as u16 * af) / 255) as u8,
                    a,
                ];
            }
        }
    }
    cairo::ImageSurface::create_for_data(bgra, cairo::Format::ARgb32, w as i32, h as i32, stride)
}
