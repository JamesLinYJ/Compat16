//! Typed drawing operations that cross from the Win16 ABI runtime to Windows.

use crate::{Win16HostDc, Win16HostDib, Win16HostGdiObject, Win16HostIcon};

/// A Win16 brush value accepted by APIs that allow COLOR_*+1 pseudo-brushes.
/// Ordinary GDI operations continue to require a mapped HGDIOBJ.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16HostBrush {
    Object(Win16HostGdiObject),
    SystemColor(u16),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win16DrawingPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win16DrawingRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// A native drawing request after guest pointers, coordinates, and handles
/// have been validated and translated by the Win16 runtime.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Win16DrawingOperation {
    SetBkColor {
        dc: Win16HostDc,
        color: u32,
    },
    SetBkMode {
        dc: Win16HostDc,
        mode: i32,
    },
    SetMapMode {
        dc: Win16HostDc,
        mode: i32,
    },
    SetRop2 {
        dc: Win16HostDc,
        mode: i32,
    },
    SetTextColor {
        dc: Win16HostDc,
        color: u32,
    },
    GetBkColor {
        dc: Win16HostDc,
    },
    GetNearestColor {
        dc: Win16HostDc,
        color: u32,
    },
    GetBkMode {
        dc: Win16HostDc,
    },
    GetMapMode {
        dc: Win16HostDc,
    },
    GetPolyFillMode {
        dc: Win16HostDc,
    },
    GetRop2 {
        dc: Win16HostDc,
    },
    GetTextColor {
        dc: Win16HostDc,
    },
    SetPolyFillMode {
        dc: Win16HostDc,
        mode: i32,
    },
    SetArcDirection {
        dc: Win16HostDc,
        direction: i32,
    },
    GetArcDirection {
        dc: Win16HostDc,
    },
    SetBrushOrg {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    GetBrushOrg {
        dc: Win16HostDc,
    },
    GetBrushOrgEx {
        dc: Win16HostDc,
    },
    GetDcOrg {
        dc: Win16HostDc,
    },
    /// Collects the native LineDDA points for later guest-thread callbacks.
    /// The guest callback address and LPARAM never cross into the host.
    LineDda {
        x_start: i32,
        y_start: i32,
        x_end: i32,
        y_end: i32,
    },
    StretchDibits {
        dc: Win16HostDc,
        destination_x: i32,
        destination_y: i32,
        destination_width: i32,
        destination_height: i32,
        source_x: i32,
        source_y: i32,
        source_width: i32,
        source_height: i32,
        dib: Win16HostDib,
        usage: u32,
        rop: u32,
    },
    MoveTo {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    LineTo {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    Rectangle {
        dc: Win16HostDc,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    },
    TextOut {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        text: Vec<u8>,
        /// Concrete Windows code page for this byte string. `None` uses the
        /// DC table's codec.
        code_page: Option<u16>,
    },
    BitBlt {
        destination: Win16HostDc,
        destination_x: i32,
        destination_y: i32,
        width: i32,
        height: i32,
        source: Option<Win16HostDc>,
        source_x: i32,
        source_y: i32,
        rop: u32,
    },
    CreateSolidBrush {
        color: u32,
    },
    GetTextExtent {
        dc: Win16HostDc,
        text: Vec<u8>,
        code_page: Option<u16>,
    },
    GetTextExtentPoint {
        dc: Win16HostDc,
        text: Vec<u8>,
    },
    SetStretchBltMode {
        dc: Win16HostDc,
        mode: i32,
    },
    GetStretchBltMode {
        dc: Win16HostDc,
    },
    SetTextAlign {
        dc: Win16HostDc,
        alignment: u32,
    },
    GetTextAlign {
        dc: Win16HostDc,
    },
    SetTextCharacterExtra {
        dc: Win16HostDc,
        extra: i32,
    },
    GetTextCharacterExtra {
        dc: Win16HostDc,
    },
    SetTextJustification {
        dc: Win16HostDc,
        extra: i32,
        breaks: i32,
    },
    SetWindowExt {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetWindowOrg {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetViewportOrg {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetViewportExt {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetWindowExtEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetViewportOrgEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetViewportExtEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    GetWindowExt {
        dc: Win16HostDc,
    },
    GetWindowOrg {
        dc: Win16HostDc,
    },
    GetViewportExt {
        dc: Win16HostDc,
    },
    GetViewportOrg {
        dc: Win16HostDc,
    },
    GetWindowExtEx {
        dc: Win16HostDc,
    },
    GetWindowOrgEx {
        dc: Win16HostDc,
    },
    GetViewportExtEx {
        dc: Win16HostDc,
    },
    GetViewportOrgEx {
        dc: Win16HostDc,
    },
    GetCurrentPositionEx {
        dc: Win16HostDc,
    },
    GetCurrentPosition {
        dc: Win16HostDc,
    },
    MoveToEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    SetWindowOrgEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    OffsetWindowOrg {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    OffsetWindowOrgEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    OffsetViewportOrg {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    OffsetViewportOrgEx {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    ScaleWindowExt {
        dc: Win16HostDc,
        x_num: i32,
        x_den: i32,
        y_num: i32,
        y_den: i32,
    },
    ScaleWindowExtEx {
        dc: Win16HostDc,
        x_num: i32,
        x_den: i32,
        y_num: i32,
        y_den: i32,
    },
    ScaleViewportExt {
        dc: Win16HostDc,
        x_num: i32,
        x_den: i32,
        y_num: i32,
        y_den: i32,
    },
    ScaleViewportExtEx {
        dc: Win16HostDc,
        x_num: i32,
        x_den: i32,
        y_num: i32,
        y_den: i32,
    },
    SaveDc {
        dc: Win16HostDc,
    },
    RestoreDc {
        dc: Win16HostDc,
        saved: i32,
    },
    SetPixel {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        color: u32,
    },
    GetPixel {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    PatBlt {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        rop: u32,
    },
    StretchBlt {
        destination: Win16HostDc,
        destination_x: i32,
        destination_y: i32,
        destination_width: i32,
        destination_height: i32,
        source: Option<Win16HostDc>,
        source_x: i32,
        source_y: i32,
        source_width: i32,
        source_height: i32,
        rop: u32,
    },
    Polyline {
        dc: Win16HostDc,
        points: Vec<Win16DrawingPoint>,
    },
    DpToLp {
        dc: Win16HostDc,
        points: Vec<Win16DrawingPoint>,
    },
    LpToDp {
        dc: Win16HostDc,
        points: Vec<Win16DrawingPoint>,
    },
    ExcludeClipRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
    },
    IntersectClipRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
    },
    GetClipBox {
        dc: Win16HostDc,
    },
    RectVisible {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
    },
    ExtTextOut {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        options: u32,
        rect: Option<Win16DrawingRect>,
        text: Vec<u8>,
        spacing: Option<Vec<i32>>,
        code_page: Option<u16>,
    },
    /// Applies `SetLayout` to the host DC. The dword is the previous layout,
    /// or `GDI_ERROR` when the host cannot change it.
    SetLayout {
        dc: Win16HostDc,
        layout: u32,
    },
    /// Reports whether this host can decode guest text with `page`.
    AcceptTextCodePage {
        page: u16,
    },
    Arc {
        dc: Win16HostDc,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
    },
    Ellipse {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
    },
    FloodFill {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        color: u32,
    },
    Pie {
        dc: Win16HostDc,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
    },
    RoundRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
        ellipse_width: i32,
        ellipse_height: i32,
    },
    OffsetClipRgn {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    Polygon {
        dc: Win16HostDc,
        points: Vec<Win16DrawingPoint>,
    },
    FillRgn {
        dc: Win16HostDc,
        region: Win16HostGdiObject,
        brush: Win16HostGdiObject,
    },
    FrameRgn {
        dc: Win16HostDc,
        region: Win16HostGdiObject,
        brush: Win16HostGdiObject,
        width: i32,
        height: i32,
    },
    InvertRgn {
        dc: Win16HostDc,
        region: Win16HostGdiObject,
    },
    PaintRgn {
        dc: Win16HostDc,
        region: Win16HostGdiObject,
    },
    SelectClipRgn {
        dc: Win16HostDc,
        region: Option<Win16HostGdiObject>,
    },
    ExtSelectClipRgn {
        dc: Win16HostDc,
        region: Option<Win16HostGdiObject>,
        mode: i32,
    },
    CombineRgn {
        destination: Win16HostGdiObject,
        source1: Win16HostGdiObject,
        source2: Option<Win16HostGdiObject>,
        mode: i32,
    },
    EqualRgn {
        region1: Win16HostGdiObject,
        region2: Win16HostGdiObject,
    },
    OffsetRgn {
        region: Win16HostGdiObject,
        x: i32,
        y: i32,
    },
    PtVisible {
        dc: Win16HostDc,
        x: i32,
        y: i32,
    },
    GetRgnBox {
        region: Win16HostGdiObject,
    },
    PtInRegion {
        region: Win16HostGdiObject,
        x: i32,
        y: i32,
    },
    SetRectRgn {
        region: Win16HostGdiObject,
        rect: Win16DrawingRect,
    },
    GetClipRgn {
        dc: Win16HostDc,
    },
    RectInRegion {
        region: Win16HostGdiObject,
        rect: Win16DrawingRect,
    },
    Chord {
        dc: Win16HostDc,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
    },
    ExtFloodFill {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        color: u32,
        fill_type: i32,
    },
    PolyPolygon {
        dc: Win16HostDc,
        valid: bool,
        polygon_count: i32,
        points: Vec<Win16DrawingPoint>,
        polygon_counts: Vec<i32>,
    },
    PolyBezier {
        dc: Win16HostDc,
        valid: bool,
        points: Vec<Win16DrawingPoint>,
    },
    PolyBezierTo {
        dc: Win16HostDc,
        valid: bool,
        points: Vec<Win16DrawingPoint>,
    },
    AbortPath {
        dc: Win16HostDc,
    },
    BeginPath {
        dc: Win16HostDc,
    },
    CloseFigure {
        dc: Win16HostDc,
    },
    EndPath {
        dc: Win16HostDc,
    },
    FillPath {
        dc: Win16HostDc,
    },
    FlattenPath {
        dc: Win16HostDc,
    },
    GetPath {
        dc: Win16HostDc,
        capacity: i32,
    },
    PathToRegion {
        dc: Win16HostDc,
    },
    SelectClipPath {
        dc: Win16HostDc,
        mode: i32,
    },
    StrokeAndFillPath {
        dc: Win16HostDc,
    },
    StrokePath {
        dc: Win16HostDc,
    },
    WidenPath {
        dc: Win16HostDc,
    },
    UserFillRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
        brush: Win16HostBrush,
    },
    UserInvertRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
    },
    UserFrameRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
        brush: Win16HostBrush,
    },
    UserDrawIcon {
        dc: Win16HostDc,
        x: i16,
        y: i16,
        icon: Win16HostIcon,
    },
    UserDrawFocusRect {
        dc: Win16HostDc,
        rect: Win16DrawingRect,
    },
    UserDrawText {
        dc: Win16HostDc,
        text: Vec<u8>,
        count: i32,
        rect: Option<Win16DrawingRect>,
        flags: u32,
    },
    UserTabbedTextOut {
        dc: Win16HostDc,
        x: i32,
        y: i32,
        text: Vec<u8>,
        tab_stops: Vec<i32>,
        tab_origin: i32,
    },
    UserGetTabbedTextExtent {
        dc: Win16HostDc,
        text: Vec<u8>,
        tab_stops: Vec<i32>,
    },
}

/// Native results are kept wider here; the Win16 runtime applies the export's
/// documented WORD or packed-WORD return convention.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Win16DrawingResult {
    Void,
    Color(u32),
    Mode(i32),
    Point {
        x: i32,
        y: i32,
    },
    Bool(bool),
    Size {
        width: i32,
        height: i32,
    },
    Object(Option<Win16HostGdiObject>),
    RegionComplexity(i32),
    Rect {
        complexity: i32,
        rect: Win16DrawingRect,
    },
    BoolPoint {
        success: bool,
        point: Win16DrawingPoint,
    },
    BoolSize {
        success: bool,
        width: i32,
        height: i32,
    },
    Points {
        success: bool,
        points: Vec<Win16DrawingPoint>,
    },
    SaveDc(i32),
    DrawText {
        height: i32,
        rect: Option<Win16DrawingRect>,
    },
    /// Tabbed USER text APIs already return packed WORD width and height.
    PackedTextExtent(u32),
    Path {
        count: i32,
        points: Vec<Win16DrawingPoint>,
        point_types: Vec<u8>,
    },
    LineDda {
        success: bool,
        points: Vec<Win16DrawingPoint>,
    },
    Dibits(i32),
    Dword(u32),
}
