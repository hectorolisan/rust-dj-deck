//! Draws the waveforms on the graphics card. As shapes of egui they are tens of thousands of triangles to send in each
//! frame, and here only a few numbers.

use eframe::egui::{Color32, PaintCallback, PaintCallbackInfo, Rect, Shape};
use eframe::egui_glow::{CallbackFn, ShaderVersion};
use eframe::glow::{self, HasContext, NativeProgram, NativeTexture, NativeUniformLocation, NativeVertexArray};
use rust_dj_core::analysis::Column;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Columns of a waveform, ready to be sent once to the graphics card.
#[derive(Clone)]
pub struct Wave {
    pub columns: Arc<Vec<Column>>,
    id: u64,
}

impl Wave {
    pub fn new(columns: Vec<Column>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            columns: Arc::new(columns),
            id: NEXT.fetch_add(1, Relaxed),
        }
    }
}

/// Which columns go in a box, and how.
pub struct Look {
    /// First column, and how many of them there are along the box.
    pub from: f64,
    pub count: f64,
    /// Of the lows, mids and highs, as a level that goes on top of the previous one.
    pub colors: [Color32; 3],
    /// Place of the shape in the shader.
    pub shape: i32,
}

/// Columns in a row of the texture: a long track does not fit in a single one.
const ROW: usize = 1024;
/// Waveforms kept on the card: the two of each deck.
const KEPT: usize = 4;

const VERTEX: &str = "
out vec2 at;
void main() {
    at = vec2(float(gl_VertexID % 2), float(gl_VertexID / 2));
    gl_Position = vec4(at * 2.0 - 1.0, 0.0, 1.0);
}";

const FRAGMENT: &str = "
in vec2 at;
out vec4 ink;
uniform sampler2D wave;
uniform int count;
uniform int base;
uniform float start;
uniform float pace;
uniform float len;
uniform int shape;
uniform vec4 colors[3];
void main() {
    float along = shape == 3 ? at.y : at.x;
    float across = shape == 3 ? at.x : 1.0 - at.y;
    float px = floor(along * len);
    int from = base + int(floor(start + px * pace));
    int to = min(max(base + int(floor(start + (px + 1.0) * pace)), from + 1), count);
    if (from < 0 || from >= count) discard;
    vec3 top = vec3(0.0);
    for (int i = from; i < to; i++) top = max(top, texelFetch(wave, ivec2(i % 1024, i / 1024), 0).rgb);
    top *= step(vec3(1.5 / 255.0), top);
    top = min(top * vec3(1.0, 1.2, 1.0), vec3(1.0));
    float level = abs(across - 0.5) / 0.46;
    if (shape == 1) level = (1.0 - across) / 0.92;
    if (shape == 2) level = across / 0.92;
    if (level < top.b) ink = colors[2];
    else if (level < top.g) ink = colors[1];
    else if (level < top.r) ink = colors[0];
    else discard;
}";

const UNIFORMS: [&str; 7] = ["count", "base", "start", "pace", "len", "shape", "colors"];

struct Card {
    program: NativeProgram,
    corners: NativeVertexArray,
    uniforms: [Option<NativeUniformLocation>; UNIFORMS.len()],
    /// The last one used is at the end.
    textures: Mutex<Vec<(u64, NativeTexture)>>,
}

static CARD: OnceLock<Card> = OnceLock::new();

/// Old cards cannot run this: without it the waveforms are drawn as shapes.
pub fn install(gl: &glow::Context) -> Result<(), String> {
    let version = ShaderVersion::get(gl);
    if !version.is_new_shader_interface() {
        return Err("the version of OpenGL is too old".into());
    }
    let precision = if version.is_embedded() {
        "precision highp float; precision highp int; precision highp sampler2D;"
    } else {
        ""
    };
    unsafe {
        let program = gl.create_program()?;
        for (kind, source) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, FRAGMENT)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, &format!("{}{precision}{source}", version.version_declaration()));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(gl.get_shader_info_log(shader));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(gl.get_program_info_log(program));
        }
        let card = Card {
            program,
            corners: gl.create_vertex_array()?,
            uniforms: UNIFORMS.map(|name| gl.get_uniform_location(program, name)),
            textures: Default::default(),
        };
        let _ = CARD.set(card);
    }
    Ok(())
}

/// `None` when the card cannot.
pub fn shape(rect: Rect, wave: &Wave, look: Look) -> Option<Shape> {
    let card = CARD.get()?;
    let wave = wave.clone();
    let paint = CallbackFn::new(move |info, painter| card.paint(painter.gl(), &info, &wave, &look));
    Some(Shape::Callback(PaintCallback {
        rect,
        callback: Arc::new(paint),
    }))
}

impl Card {
    /// Leaves the texture of a waveform in use.
    unsafe fn texture(&self, gl: &glow::Context, wave: &Wave) {
        let mut textures = self.textures.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = textures.iter().position(|(id, _)| *id == wave.id) {
            let found = textures.remove(at);
            unsafe { gl.bind_texture(glow::TEXTURE_2D, Some(found.1)) };
            textures.push(found);
            return;
        }
        let texture = if textures.len() < KEPT {
            unsafe { gl.create_texture() }.ok()
        } else {
            Some(textures.remove(0).1)
        };
        let Some(texture) = texture else { return };
        let mut texels = wave.columns.to_vec();
        texels.resize(texels.len().next_multiple_of(ROW), [0; 3]);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for filter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, filter, glow::NEAREST as i32);
            }
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGB8 as i32,
                ROW as i32,
                (texels.len() / ROW) as i32,
                0,
                glow::RGB,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(texels.as_flattened())),
            );
        }
        textures.push((wave.id, texture));
    }

    fn paint(&self, gl: &glow::Context, info: &PaintCallbackInfo, wave: &Wave, look: &Look) {
        let size = info.viewport_in_pixels();
        let len = if look.shape == 3 { size.height_px } else { size.width_px };
        let [count, base, start, pace, length, shape, colors] = self.uniforms.each_ref().map(Option::as_ref);
        let inks: Vec<f32> = look
            .colors
            .iter()
            .flat_map(|c| c.to_array().map(|v| f32::from(v) / 255.0))
            .collect();
        unsafe {
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            self.texture(gl, wave);
            gl.uniform_1_i32(count, wave.columns.len() as i32);
            // Apart, or a long track would run out of decimals.
            gl.uniform_1_i32(base, look.from.floor() as i32);
            gl.uniform_1_f32(start, look.from.rem_euclid(1.0) as f32);
            gl.uniform_1_f32(pace, (look.count / f64::from(len.max(1))) as f32);
            gl.uniform_1_f32(length, len as f32);
            gl.uniform_1_i32(shape, look.shape);
            gl.uniform_4_f32_slice(colors, &inks);
            gl.bind_vertex_array(Some(self.corners));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }
}
