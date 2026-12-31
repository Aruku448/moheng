use bytemuck::{Pod, Zeroable};
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Quad {
    pub rect: [f32; 4],   // x,y,w,h document pixels
    pub uv: [f32; 4],     // u0,v0,u1,v1 normalized
    pub color: [f32; 4],  // straight sRGB
    pub border: [f32; 4], // straight sRGB
    pub params: [f32; 4], // mode(0 rounded rect,1 texture,2 segment),radius,border_width,layer
}
pub struct Sprite {
    pub uv: [f32; 4],
    pub layer: u32,
    pub left: i32,
    pub top: i32,
    pub w: u32,
    pub h: u32,
    pub advance: f32,
}
// atlas.rs: Atlas::new(), .glyph(&mut self,fonts:&crate::fonts::FontSet,ch:char,face:crate::fonts::TextFace,em:f32)->Sprite, .formula(&mut self,f:&std::sync::Arc<crate::math::CachedFormula>)->Sprite
// Atlas pub pages:Vec<Vec<u8>> RGBA8 premultiplied sRGB 2048x2048 per page, glyph white alpha, formula colored. Sprite zero size if no ink. offsets relative baseline for glyph; formula use pixmap origin.
// scene.rs: pub fn build(layout:&crate::layout::CachedLayout,fonts:&crate::fonts::FontSet,sf:f32,atlas:&mut crate::atlas::Atlas)->Vec<Quad> includes shadow and paper in document space. No scrollbar.
// batch.rs: pub struct Batch; impl Batch::new(device:&wgpu::Device,queue:&wgpu::Queue,format:wgpu::TextureFormat,pages:&[Vec<u8>],quads:&[Quad])->Self; .draw(&self,device:&wgpu::Device,queue:&wgpu::Queue,encoder:&mut wgpu::CommandEncoder,view:&wgpu::TextureView,width:u32,height:u32,scroll:f32,total_height:f32,sf:f32) includes clear and scrollbar.
