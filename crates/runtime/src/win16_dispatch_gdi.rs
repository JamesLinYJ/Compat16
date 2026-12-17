//! Runtime request arms owned by the Gdi service group.

use crate::invocation::{GuestExecution, ReturnSite, Win16Call};

use win16_abi::{Win16ApiRequest, Win16ExportDescriptor};

use super::Win16State;
use super::gdi;
use crate::{DiagnosticKind as Kind, RuntimeError, RuntimeHost};

impl Win16State {
    pub(super) fn dispatch_gdi(
        &mut self,
        request: Win16ApiRequest,
        execution: GuestExecution<'_>,
        host: &mut impl RuntimeHost,
        descriptor: &Win16ExportDescriptor,
        return_to: (u16, u16, u32),
    ) -> Result<Option<u8>, RuntimeError> {
        let GuestExecution { cpu, dos, memory } = execution;

        let (return_selector, return_offset, return_sp) = return_to;
        let value = match request {
            request @ Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::BitBlt { .. }
                | win16_abi::Win16GdiDrawingRequest::PatBlt { .. }
                | win16_abi::Win16GdiDrawingRequest::StretchBlt { .. },
            ) => match prepare_bitmap_transfer(request) {
                None => 0,
                Some(request) => self.drawing(request, memory, host)?,
            },
            Win16ApiRequest::GdiObjects(
                request @ (win16_abi::Win16GdiObjectsRequest::CreateMetaFile { .. }
                | win16_abi::Win16GdiObjectsRequest::CloseMetaFile { .. }
                | win16_abi::Win16GdiObjectsRequest::GetMetaFile { .. }
                | win16_abi::Win16GdiObjectsRequest::PlayMetaFile { .. }
                | win16_abi::Win16GdiObjectsRequest::PlayMetaFileRecord { .. }
                | win16_abi::Win16GdiObjectsRequest::CopyMetaFile { .. }
                | win16_abi::Win16GdiObjectsRequest::DeleteMetaFile { .. }),
            ) => self.execute_metafile(request, &mut cpu.regs, memory, host)?,
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::EnumMetaFile {
                dc,
                metafile,
                procedure,
                parameter,
            }) => {
                return self.begin_enum_metafile(
                    Win16Call {
                        registers: &mut cpu.regs,
                        memory,
                        host,
                    },
                    dc,
                    metafile,
                    procedure,
                    parameter,
                    return_to,
                );
            }
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::EnumObjects {
                dc,
                object_type,
                callback,
                parameter,
            }) => {
                return self.begin_enum_objects(
                    GuestExecution { cpu, dos, memory },
                    host,
                    dc,
                    object_type,
                    (callback, parameter),
                    return_to,
                );
            }
            Win16ApiRequest::GdiDevice(request) => {
                if Self::device_requests_abort(&request)
                    .is_some_and(|dc| self.guest_gdi.abort_proc(dc).is_some())
                {
                    return self.begin_print_abort(
                        cpu,
                        dos,
                        memory,
                        request,
                        (return_selector, return_offset, return_sp),
                        descriptor.return_kind,
                    );
                }
                self.execute_gdi_device(request, memory, host)?
            }
            Win16ApiRequest::GdiSpool(win16_abi::Win16GdiSpoolRequest::QueryAbort { dc, code }) => {
                return self.begin_query_abort(
                    GuestExecution { cpu, dos, memory },
                    dc,
                    code,
                    ReturnSite {
                        return_to: (return_selector, return_offset, return_sp),
                        return_kind: descriptor.return_kind,
                    },
                );
            }
            Win16ApiRequest::GdiSpool(request) => self.execute_gdi_spool(request, memory, host)?,
            Win16ApiRequest::GdiServices(request) => {
                self.execute_gdi_services(request, memory, host)?
            }
            Win16ApiRequest::GdiInternal(request) => {
                // GDI.613 is EnumFontFamiliesEx. The internal table still owns
                // the gap result; this arm is the guest-visible call.
                if request.ordinal == 613 {
                    return self.begin_enum_font_families_ex(
                        cpu,
                        dos,
                        memory,
                        host,
                        request,
                        (return_selector, return_offset, return_sp),
                    );
                }
                self.execute_gdi_internal(request, memory, host)?
            }
            request @ (Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::AbortPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::Arc {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::BeginPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::Chord {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::CloseFigure { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::CombineRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::DPtoLP {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::Ellipse { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::EndPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::EqualRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ExcludeClipRect { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ExtFloodFill { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ExtSelectClipRgn { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::ExtTextOut {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::FillPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::FillRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::FlattenPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::FloodFill { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::FrameRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetArcDirection { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetBkColor {
                ..
            })
            | Win16ApiRequest::GdiText(
                win16_abi::Win16GdiTextRequest::GetNearestColor { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetBkMode {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetBrushOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetBrushOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetClipBox { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetClipRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetCurrentPosition { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetCurrentPositionEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetDcOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetMapMode { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetPixel { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetPolyFillMode { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetRgnBox { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetRop2 { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetStretchBltMode { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetTextAlign {
                ..
            })
            | Win16ApiRequest::GdiText(
                win16_abi::Win16GdiTextRequest::GetTextCharacterExtra { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetTextColor {
                ..
            })
            | Win16ApiRequest::GdiText(
                win16_abi::Win16GdiTextRequest::GetTextExtentPoint { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetViewportExt { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetViewportExtEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetViewportOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetViewportOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetWindowExt { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetWindowExtEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetWindowOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::GetWindowOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::IntersectClipRect { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::InvertRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::LPtoDP {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::MoveToEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::OffsetClipRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::OffsetRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::OffsetViewportOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::OffsetViewportOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::OffsetWindowOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::OffsetWindowOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PaintRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PathToRegion { .. },
            )
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::Pie {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PolyBezier { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PolyBezierTo { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PolyPolygon { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::Polygon { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::Polyline { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PtInRegion { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::PtVisible { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::RectInRegion { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::RectVisible { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::RestoreDC { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::RoundRect { .. },
            )
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::SaveDC {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ScaleViewportExt { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ScaleViewportExtEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ScaleWindowExt { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::ScaleWindowExtEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SelectClipPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SelectClipRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetArcDirection { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetBrushOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetPixel { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetPolyFillMode { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetRectRgn { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetStretchBltMode { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::SetTextAlign {
                ..
            })
            | Win16ApiRequest::GdiText(
                win16_abi::Win16GdiTextRequest::SetTextCharacterExtra { .. },
            )
            | Win16ApiRequest::GdiText(
                win16_abi::Win16GdiTextRequest::SetTextJustification { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetViewportExt { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetViewportExtEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetViewportOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetViewportOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetWindowExt { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetWindowExtEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetWindowOrg { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetWindowOrgEx { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::StrokeAndFillPath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::StrokePath { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::WidenPath { .. },
            )) => self.drawing(request, memory, host)?,
            request @ (Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::SetBkColor {
                ..
            })
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::SetBkMode {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetMapMode { .. },
            )
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::SetRop2 { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::SetTextColor {
                ..
            })
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::MoveTo {
                ..
            })
            | Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::LineTo {
                ..
            })
            | Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::Rectangle { .. },
            )
            | Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::TextOut {
                ..
            })
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateSolidBrush { .. },
            )
            | Win16ApiRequest::GdiText(
                win16_abi::Win16GdiTextRequest::GetTextExtent { .. },
            )) => self.drawing(request, memory, host)?,
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::CreatePen {
                style,
                width,
                color,
            }) => u32::from(self.create_pen(style, width, color, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::CreatePenIndirect {
                logpen,
            }) => u32::from(self.create_pen_indirect(logpen, host)?),
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::CreateFont {
                height,
                width,
                escapement,
                orientation,
                weight,
                italic,
                underline,
                strikeout,
                char_set,
                out_precision,
                clip_precision,
                quality,
                pitch_and_family,
                face_name,
            }) => u32::from(self.create_object(
                crate::Win16GdiObjectOperation::CreateFont {
                    height,
                    width,
                    escapement,
                    orientation,
                    weight,
                    italic,
                    underline,
                    strikeout,
                    char_set,
                    out_precision,
                    clip_precision,
                    quality,
                    pitch_and_family,
                    face_name,
                },
                host,
            )?),
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::CreateFontIndirect {
                logfont,
            }) => u32::from(self.create_font_indirect(logfont, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::CreateBitmap {
                width,
                height,
                planes,
                bits_per_pixel,
                bits,
            }) => u32::from(self.create_bitmap(
                memory,
                (width, height),
                planes,
                bits_per_pixel,
                bits,
                host,
            )?),
            Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateBitmapIndirect { bitmap },
            ) => u32::from(self.create_bitmap_indirect(memory, bitmap, host)?),
            Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateBrushIndirect { logbrush },
            ) => u32::from(self.create_brush_indirect(memory, logbrush, host)?),
            Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateCompatibleBitmap { dc, width, height },
            ) => u32::from(self.create_compatible_bitmap(dc, width, height, host)?),
            request @ (Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateEllipticRgn { .. },
            )
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateEllipticRgnIndirect { .. },
            )
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreatePolygonRgn { .. },
            )
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateRectRgn { .. },
            )
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateRectRgnIndirect { .. },
            )
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateRoundRectRgn { .. },
            )
            | Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreatePolyPolygonRgn { .. },
            )) => u32::from(self.create_region(request, host)?),
            Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::CreateCompatibleDc { source },
            ) => u32::from(self.create_compatible_dc(source, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::CreateDc {
                driver,
                device,
                output,
                init_data,
            }) => u32::from(self.create_dc(driver, device, output, init_data, memory, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::CreateIc {
                driver,
                device,
                output,
                init_data,
            }) => u32::from(self.create_ic(driver, device, output, init_data, memory, host)?),
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetOutlineTextMetrics {
                dc,
                count,
                output,
            }) => u32::from(self.get_outline_text_metrics(dc, count, output, memory, host)?),
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetTextMetrics {
                dc,
                output,
            }) => u32::from(self.get_text_metrics(dc, output, memory, host)?),
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::GetTextFace {
                dc,
                count,
                output,
            }) => self.get_text_face(dc, count, output, memory, host)? as u16 as u32,
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::DeleteDc { dc }) => {
                u32::from(self.delete_dc(dc, host)?)
            }
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::GetDeviceCaps {
                dc,
                index,
            }) => self.get_device_caps(dc, index, host)? as u16 as u32,
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::EnumFonts {
                dc,
                face_name,
                callback,
                parameter,
            }) => {
                return self.begin_enum_fonts(
                    GuestExecution { cpu, dos, memory },
                    host,
                    (super::font_callback::FontEnumerationMode::Fonts, dc),
                    face_name.as_deref(),
                    (callback, parameter),
                    (return_selector, return_offset, return_sp),
                );
            }
            Win16ApiRequest::GdiText(win16_abi::Win16GdiTextRequest::EnumFontFamilies {
                dc,
                face_name,
                callback,
                parameter,
            }) => {
                return self.begin_enum_fonts(
                    GuestExecution { cpu, dos, memory },
                    host,
                    (super::font_callback::FontEnumerationMode::Families, dc),
                    face_name.as_deref(),
                    (callback, parameter),
                    (return_selector, return_offset, return_sp),
                );
            }
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::GetMetaFileBits {
                metafile,
            }) => {
                // The WOW16 GDI entry checks GlobalHandle's AX, then returns
                // the input unchanged. In particular a selector alias is not
                // replaced by the canonical HGLOBAL from that DWORD query.
                if self.global_handle_of(metafile) as u16 != 0 {
                    u32::from(metafile)
                } else {
                    0
                }
            }
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::SetMetaFileBits {
                bits,
            }) => {
                // GDI.160's actual WOW16 assembly entry returns hBits as-is;
                // the distinct .196 entry below performs the shared conversion.
                u32::from(bits)
            }
            Win16ApiRequest::GdiObjects(
                win16_abi::Win16GdiObjectsRequest::SetMetaFileBitsBetter { bits },
            ) => {
                use super::global_memory::GlobalMemoryCaller;
                use win16_abi::global::{GMEM_DDESHARE, GMEM_MODIFY};
                // This allocation becomes shared on behalf of GDI, whose
                // builtin module has an identity but no guest code selector.
                let caller = self
                    .modules
                    .by_name(b"GDI")
                    .map(GlobalMemoryCaller::BuiltinModule);
                let result = self.kernel_global_realloc_with_caller(
                    bits,
                    0,
                    GMEM_MODIFY | GMEM_DDESHARE,
                    caller,
                    memory,
                    host,
                )?;
                super::dispatch_kernel::finish_global_heap_call(&mut cpu.regs);
                u32::from(result)
            }
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::GetStockObject {
                index,
            }) => u32::from(self.get_stock_object(index, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::SelectObject {
                dc,
                object,
            }) => u32::from(self.select_object(dc, object, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::DeleteObject {
                object,
            }) => u32::from(self.delete_object(object, memory, host)?),
            Win16ApiRequest::GdiObjects(win16_abi::Win16GdiObjectsRequest::UnrealizeObject {
                object,
            }) => u32::from(self.unrealize_object(object, host)?),
            Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::MulDiv {
                multiplicand,
                multiplier,
                divisor,
            }) => gdi::mul_div16(multiplicand, multiplier, divisor) as u16 as u32,
            Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::LineDda {
                x_start,
                y_start,
                x_end,
                y_end,
                callback,
                data,
            }) => {
                return self.begin_line_dda(
                    GuestExecution { cpu, dos, memory },
                    host,
                    (x_start, y_start),
                    (x_end, y_end),
                    (callback, data),
                    ReturnSite {
                        return_to: (return_selector, return_offset, return_sp),
                        return_kind: descriptor.return_kind,
                    },
                );
            }
            _ => {
                return Err(RuntimeError::new(
                    Kind::InternalInvariant,
                    "Win16 request reached a dispatch group that does not own it",
                ));
            }
        };
        self.complete_return(
            &mut cpu.regs,
            return_selector,
            return_offset,
            return_sp,
            value,
            descriptor.return_kind,
        )
    }
}

/// Whether a ternary raster operation reads a source bitmap.
///
/// `NOMIRRORBITMAP` (`0x80000000`) and `CAPTUREBLT` (`0x40000000`) sit beside the
/// ROP3 index. After those flags are cleared, the operation uses a source when
/// the two source nibbles of the ROP3 index differ. `BitBlt` and `StretchBlt`
/// then ignore `hdcSrc`, including a handle that is not a device context.
/// `PatBlt` fails when the operation uses a source.
/// <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-bitblt>
/// <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-stretchblt>
/// <https://learn.microsoft.com/en-us/windows/win32/gdi/pattern-block-transfer>
/// <https://learn.microsoft.com/en-us/windows/win32/gdi/ternary-raster-operations>
/// <https://ftp.zx.net.nz/pub/archive/ftp.microsoft.com/MISC/KB/en-us/71/104.HTM>
fn raster_operation_uses_source(rop: u32) -> bool {
    let rop = rop & !0xC000_0000;
    ((rop & 0xCCCC_0000) >> 2) != (rop & 0x3333_0000)
}

/// Clears an unused source DC. `None` is `PatBlt`'s documented zero failure for
/// a raster operation that reads a source, and that failure does not call the
/// host or change guest memory.
fn prepare_bitmap_transfer(request: Win16ApiRequest) -> Option<Win16ApiRequest> {
    match request {
        Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::PatBlt {
            dc,
            x,
            y,
            width,
            height,
            rop,
        }) => {
            if raster_operation_uses_source(rop) {
                None
            } else {
                Some(Win16ApiRequest::GdiDrawing(
                    win16_abi::Win16GdiDrawingRequest::PatBlt {
                        dc,
                        x,
                        y,
                        width,
                        height,
                        rop,
                    },
                ))
            }
        }
        Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::BitBlt {
            destination,
            destination_x,
            destination_y,
            width,
            height,
            source,
            source_x,
            source_y,
            rop,
        }) => {
            let source = if raster_operation_uses_source(rop) {
                source
            } else {
                0
            };
            Some(Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::BitBlt {
                    destination,
                    destination_x,
                    destination_y,
                    width,
                    height,
                    source,
                    source_x,
                    source_y,
                    rop,
                },
            ))
        }
        Win16ApiRequest::GdiDrawing(win16_abi::Win16GdiDrawingRequest::StretchBlt {
            destination,
            destination_x,
            destination_y,
            width,
            height,
            source,
            source_x,
            source_y,
            source_width,
            source_height,
            rop,
        }) => {
            let source = if raster_operation_uses_source(rop) {
                source
            } else {
                0
            };
            Some(Win16ApiRequest::GdiDrawing(
                win16_abi::Win16GdiDrawingRequest::StretchBlt {
                    destination,
                    destination_x,
                    destination_y,
                    width,
                    height,
                    source,
                    source_x,
                    source_y,
                    source_width,
                    source_height,
                    rop,
                },
            ))
        }
        other => Some(other),
    }
}

#[cfg(test)]
#[path = "win16_gdi_rectangle_predicate_tests.rs"]
mod rectangle_predicate_tests;

#[cfg(test)]
#[path = "win16_dispatch_set_rect_rgn_tests.rs"]
mod set_rect_rgn_tests;

#[cfg(test)]
#[path = "win16_bitmap_transfer_tests.rs"]
mod bitmap_transfer_tests;
