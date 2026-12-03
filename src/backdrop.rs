use crate::i18n::{text as tr};
use eframe::{
    egui::{self, PaintCallbackInfo, Rect, Shape},
    egui_glow::CallbackFn,
    glow::{self, HasContext},
};
use std::sync::{Arc, Mutex};

const BLUR_SIGMA: f32 = 6.0;

#[derive(Clone, Default)]
pub struct Backdrop(Arc<Mutex<State>>);

#[derive(Default)]
enum State {
    #[default]
    Uninitialized,
    Ready(Blur),
    Unavailable,
}

impl Backdrop {
    pub fn install(ctx: &egui::Context) -> Self {
        let backdrop = Self::default();
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("menu-backdrop"), backdrop.clone()));
        backdrop
    }

    pub fn shape(ctx: &egui::Context, rect: Rect, rounding: u8, light: bool) -> Option<Shape> {
        let backdrop = ctx.data(|data| data.get_temp::<Self>(egui::Id::new("menu-backdrop")))?;
        Some(Shape::Callback(egui::PaintCallback {
            rect,
            callback: Arc::new(CallbackFn::new(move |info, painter| {
                backdrop.paint(painter.gl(), painter.intermediate_fbo(), info, f32::from(rounding), light);
            })),
        }))
    }

    fn paint(&self, gl: &glow::Context, target: Option<glow::Framebuffer>, info: PaintCallbackInfo, rounding: f32, light: bool) {
        let Ok(mut state) = self.0.lock() else { return };
        if matches!(*state, State::Uninitialized) {
            *state = match Blur::new(gl) {
                Ok(blur) => State::Ready(blur),
                Err(error) => {
                    eprintln!("NFM menu backdrop: {error}");
                    State::Unavailable
                }
            };
        }
        if let State::Ready(blur) = &mut *state {
            blur.draw(gl, target, info, rounding, light);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        if let Ok(mut state) = self.0.lock()
            && let State::Ready(blur) = std::mem::replace(&mut *state, State::Unavailable)
        {
            unsafe {
                gl.delete_program(blur.program);
                gl.delete_framebuffer(blur.intermediate);
                for texture in blur.textures {
                    gl.delete_texture(texture);
                }
                gl.delete_vertex_array(blur.vao);
            }
        }
    }
}

struct Blur {
    program: glow::Program,
    textures: [glow::Texture; 2],
    intermediate: glow::Framebuffer,
    vao: glow::VertexArray,
    texture_size: [i32; 2],
    copy: Option<glow::UniformLocation>,
    storage: Option<glow::UniformLocation>,
    bounds: Option<glow::UniformLocation>,
    sigma: Option<glow::UniformLocation>,
    tap_radius: Option<glow::UniformLocation>,
    corner_radius: Option<glow::UniformLocation>,
    vertical_pass: Option<glow::UniformLocation>,
    light_theme: Option<glow::UniformLocation>,
}

impl Blur {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let version = gl.version();
        if version.major < 3 {
            return Err(tr("opengl_3_0_is_required").into());
        }
        let prefix = if version.is_embedded { "#version 300 es\nprecision highp float;\n" }
            else if (version.major, version.minor) >= (3, 3) { "#version 330 core\n" }
            else { "#version 130\n" };
        let program = link_shaders(gl, prefix)?;
        unsafe {
            let vao = gl.create_vertex_array().inspect_err(|_| gl.delete_program(program))?;
            let intermediate = gl.create_framebuffer().inspect_err(|_| {
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
            })?;
            let source = gl.create_texture().inspect_err(|_| {
                gl.delete_framebuffer(intermediate);
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
            })?;
            let scratch = gl.create_texture().inspect_err(|_| {
                gl.delete_texture(source);
                gl.delete_framebuffer(intermediate);
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
            })?;
            let textures = [source, scratch];
            gl.active_texture(glow::TEXTURE0);
            for texture in textures {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                for property in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, property, glow::LINEAR as i32);
                }
                for property in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, property, glow::CLAMP_TO_EDGE as i32);
                }
            }
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "backdrop").as_ref(), 0);
            let uniform = |name| gl.get_uniform_location(program, name);
            Ok(Self {
                program, textures, intermediate, vao, texture_size: [0, 0],
                copy: uniform("copy_bounds"), storage: uniform("storage_size"),
                bounds: uniform("panel_bounds"), sigma: uniform("sigma"),
                tap_radius: uniform("tap_radius"), corner_radius: uniform("corner_radius"),
                vertical_pass: uniform("vertical_pass"),
                light_theme: uniform("light_theme"),
            })
        }
    }

    fn draw(&mut self, gl: &glow::Context, target: Option<glow::Framebuffer>, info: PaintCallbackInfo, rounding: f32, light: bool) {
        let area = info.viewport_in_pixels();
        let (x, y, width, height) = (area.left_px, area.from_bottom_px, area.width_px, area.height_px);
        if width <= 0 || height <= 0 {
            return;
        }
        let sigma = (info.pixels_per_point * BLUR_SIGMA).clamp(1.0, 12.0);
        let tap_radius = (3.0 * sigma).ceil() as i32;
        let padding = tap_radius + 1;
        let left = (x - padding).max(0);
        let bottom = (y - padding).max(0);
        let right = (x + width + padding).min(info.screen_size_px[0] as i32);
        let top = (y + height + padding).min(info.screen_size_px[1] as i32);
        let (copy_width, copy_height) = (right - left, top - bottom);
        if copy_width <= 0 || copy_height <= 0 {
            return;
        }
        // egui has already drawn the content behind this menu and will restore the painter state
        // after the callback. Copy only the menu area and its blur margin from the current target.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            let [source, scratch] = self.textures;
            if copy_width > self.texture_size[0] || copy_height > self.texture_size[1] {
                let [texture_width, texture_height] = [copy_width.max(self.texture_size[0]), copy_height.max(self.texture_size[1])];
                for texture in self.textures {
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32,
                        texture_width, texture_height, 0, glow::RGBA, glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(None));
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.intermediate));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(scratch), 0);
                let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                gl.bind_framebuffer(glow::FRAMEBUFFER, target);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    self.texture_size = [0, 0];
                    return;
                }
                self.texture_size = [texture_width, texture_height];
            }
            gl.bind_texture(glow::TEXTURE_2D, Some(source));
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, left, bottom, copy_width, copy_height);
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.uniform_4_f32(self.copy.as_ref(), left as f32, bottom as f32, copy_width as f32, copy_height as f32);
            gl.uniform_2_f32(self.storage.as_ref(), self.texture_size[0] as f32, self.texture_size[1] as f32);
            gl.uniform_4_f32(self.bounds.as_ref(), x as f32, y as f32, width as f32, height as f32);
            gl.uniform_1_f32(self.sigma.as_ref(), sigma);
            gl.uniform_1_i32(self.tap_radius.as_ref(), tap_radius);
            gl.uniform_1_f32(self.corner_radius.as_ref(), info.pixels_per_point * rounding);
            gl.uniform_1_i32(self.light_theme.as_ref(), i32::from(light));

            // The first pass also filters the margin needed by the second pass.
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.intermediate));
            gl.viewport(0, 0, copy_width, copy_height);
            gl.disable(glow::SCISSOR_TEST);
            gl.uniform_1_i32(self.vertical_pass.as_ref(), 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            gl.bind_framebuffer(glow::FRAMEBUFFER, target);
            gl.viewport(x, y, width, height);
            gl.enable(glow::SCISSOR_TEST);
            gl.bind_texture(glow::TEXTURE_2D, Some(scratch));
            gl.uniform_1_i32(self.vertical_pass.as_ref(), 1);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }
}

fn compile(gl: &glow::Context, kind: u32, prefix: &str, source: &str) -> Result<glow::Shader, String> {
    unsafe {
        let shader = gl.create_shader(kind)?;
        gl.shader_source(shader, &format!("{prefix}{source}"));
        gl.compile_shader(shader);
        if gl.get_shader_compile_status(shader) { Ok(shader) }
        else {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            Err(log)
        }
    }
}

fn link_shaders(gl: &glow::Context, prefix: &str) -> Result<glow::Program, String> {
    unsafe {
        let vertex = compile(gl, glow::VERTEX_SHADER, prefix, VERTEX)?;
        let fragment = compile(gl, glow::FRAGMENT_SHADER, prefix, FRAGMENT)
            .inspect_err(|_| gl.delete_shader(vertex))?;
        let program = gl.create_program().inspect_err(|_| {
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);
        })?;
        gl.attach_shader(program, vertex);
        gl.attach_shader(program, fragment);
        gl.link_program(program);
        gl.detach_shader(program, vertex);
        gl.detach_shader(program, fragment);
        gl.delete_shader(vertex);
        gl.delete_shader(fragment);
        if gl.get_program_link_status(program) { Ok(program) }
        else {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            Err(log)
        }
    }
}

const VERTEX: &str = r#"
void main() {
    vec2 corner = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAGMENT: &str = r#"
uniform sampler2D backdrop;
uniform vec4 copy_bounds;
uniform vec2 storage_size;
uniform vec4 panel_bounds;
uniform float sigma;
uniform int tap_radius;
uniform float corner_radius;
uniform bool vertical_pass;
uniform bool light_theme;
out vec4 fragment;

vec3 sample_backdrop(vec2 position) {
    vec2 uv = clamp(position, vec2(0.5), copy_bounds.zw - 0.5) / storage_size;
    return texture(backdrop, uv).rgb;
}

void main() {
    vec2 copied = gl_FragCoord.xy;
    vec2 axis = vec2(1.0, 0.0);
    if (vertical_pass) {
        copied -= copy_bounds.xy;
        axis = vec2(0.0, 1.0);
    }
    vec3 blurred = sample_backdrop(copied);
    float total_weight = 1.0;
    for (int tap = 1; tap <= tap_radius; tap += 2) {
        float distance = float(tap) / sigma;
        float next_distance = float(tap + 1) / sigma;
        float weight = exp(-0.5 * distance * distance);
        float next_weight = tap < tap_radius ? exp(-0.5 * next_distance * next_distance) : 0.0;
        // Linear filtering combines two adjacent pixels without skipping samples.
        float pair_weight = weight + next_weight;
        vec2 offset = axis * (float(tap) + next_weight / pair_weight);
        blurred += (sample_backdrop(copied - offset) + sample_backdrop(copied + offset)) * pair_weight;
        total_weight += 2.0 * pair_weight;
    }
    blurred /= total_weight;
    if (!vertical_pass) {
        fragment = vec4(blurred, 1.0);
        return;
    }

    vec2 half_size = panel_bounds.zw * 0.5;
    vec2 panel = gl_FragCoord.xy - panel_bounds.xy;
    float radius = min(corner_radius, min(half_size.x, half_size.y));
    vec2 q = abs(panel - half_size) - half_size + radius;
    float distance = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float alpha = 1.0 - smoothstep(-0.75, 0.55, distance);
    if (alpha == 0.0) discard;

    float height = panel.y / panel_bounds.w;
    vec3 glass_tint = light_theme
        ? mix(vec3(0.70, 0.75, 0.81), vec3(0.79, 0.83, 0.88), height)
        : vec3(mix(0.035, 0.075, height));
    vec3 rgb = mix(blurred, glass_tint, light_theme ? 0.31 : 0.34);
    fragment = vec4(rgb * alpha, alpha);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use winit::platform::windows::EventLoopBuilderExtWindows;

    struct Samples {
        profiles: [Vec<u8>; 2],
        blank_surface: [u8; 2],
    }

    struct Probe {
        backdrop: Backdrop,
        samples: Arc<Mutex<Vec<Samples>>>,
        timeout: Instant,
    }

    impl eframe::App for Probe {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            let theme_index = self.samples.lock().unwrap().len();
            if theme_index >= 2 || Instant::now() >= self.timeout {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let size = ui.max_rect();
                let panel = Rect::from_min_max(egui::pos2(20.0, 20.0), egui::pos2(160.0, 110.0));
                ui.painter().rect_filled(size, 0, egui::Color32::from_gray(28));
                let vertical = Rect::from_min_max(egui::pos2(76.0, 0.0), egui::pos2(79.0, size.bottom()));
                let horizontal = Rect::from_min_max(egui::pos2(104.0, 76.0), egui::pos2(size.right(), 79.0));
                ui.painter().rect_filled(vertical, 0, egui::Color32::WHITE);
                ui.painter().rect_filled(horizontal, 0, egui::Color32::WHITE);
                ui.painter().add(Backdrop::shape(ctx, panel, 11, theme_index == 1).unwrap());
                if theme_index == 1 {
                    let blank = Rect::from_min_max(egui::pos2(166.0, 0.0), size.max);
                    ui.painter().rect_filled(blank, 0, egui::Color32::from_gray(251));
                    let menu = Rect::from_min_max(egui::pos2(179.0, 25.0), egui::pos2(233.0, 110.0));
                    ui.painter().add(Backdrop::shape(ctx, menu, 11, true).unwrap());
                }

                let samples = self.samples.clone();
                ui.painter().add(Shape::Callback(egui::PaintCallback {
                    rect: panel,
                    callback: Arc::new(CallbackFn::new(move |info, painter| {
                        let gl = painter.gl();
                        let read_red = |x: i32, y: i32| {
                                let x = (x as f32 * info.pixels_per_point) as i32;
                                let y = info.screen_size_px[1] as i32 - (y as f32 * info.pixels_per_point) as i32 - 1;
                                let mut rgba = [0_u8; 4];
                                unsafe {
                                    gl.read_pixels(x, y, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE,
                                        glow::PixelPackData::Slice(Some(&mut rgba)));
                                }
                                rgba[0]
                        };
                        let profiles = [false, true].map(|vertical| {
                            (45..=77).map(|position| {
                                let (x, y) = if vertical { (130, position) } else { (position, 45) };
                                read_red(x, y)
                            }).collect()
                        });
                        let blank_surface = [read_red(169, 65), read_red(206, 65)];
                        let mut samples = samples.lock().unwrap();
                        if samples.len() == theme_index { samples.push(Samples { profiles, blank_surface }); }
                    })),
                }));
            });
            ctx.request_repaint_after(Duration::from_millis(40));
        }

        fn on_exit(&mut self, gl: Option<&glow::Context>) {
            if let Some(gl) = gl {
                self.backdrop.destroy(gl);
            }
        }
    }

    #[test]
    #[ignore = "requires a native Windows OpenGL context"]
    fn blends_pixels_from_behind_the_menu() {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let output = samples.clone();
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([240.0, 160.0]).with_visible(false),
            event_loop_builder: Some(Box::new(|builder| { builder.with_any_thread(true); })),
            ..Default::default()
        };
        eframe::run_native("NFM backdrop renderer test", options, Box::new(move |cc| {
            Ok(Box::new(Probe { backdrop: Backdrop::install(&cc.egui_ctx),
                samples, timeout: Instant::now() + Duration::from_secs(3) }))
        })).unwrap();
        let samples = output.lock().unwrap();
        assert_eq!(samples.len(), 2, "the OpenGL callback should render both themes");
        assert!(samples[1].profiles[0][0] > samples[0].profiles[0][0] + 35);
        let [background, menu] = samples[1].blank_surface;
        assert!((12..=31).contains(&background.saturating_sub(menu)), "{background}, {menu}");
        for profile in samples.iter().flat_map(|theme| &theme.profiles) {
            let far = profile[0];
            let near = profile[27];
            let on_stripe = profile[32];
            assert!(near > far.saturating_add(8), "{profile:?}");
            assert!(on_stripe < 235 && on_stripe >= near, "{profile:?}");
            assert!(profile.windows(2).all(|pair| pair[1].saturating_add(2) >= pair[0]), "{profile:?}");
        }
    }
}
