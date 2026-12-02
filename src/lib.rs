use bevy::image::{
    CompressedImageFormats, ImageAddressMode, ImageSampler, ImageSamplerDescriptor, ImageType,
};
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::math::Affine2;
use bevy::pbr::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::render::mesh::VertexAttributeValues;
use bevy::render::render_asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::render::settings::{InstanceFlags, RenderCreation, WgpuSettings};
use bevy::render::RenderPlugin;
use bevy::log::{BoxedLayer, LogPlugin};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::render::camera::RenderTarget;
use bevy::render::mesh::PrimitiveTopology;
use bevy::render::view::NoFrustumCulling;
use bevy::window::WindowResolution;
use tracing::Subscriber;
use tracing_subscriber::{layer::Context, Layer};
use std::collections::HashMap;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

const JOY_RADIUS: f32 = 70.0;
const GRAVITY: f32 = 60.0;
const JUMP_SPEED: f32 = 22.0;
const WALK_SPEED: f32 = 16.0;
const PLAYER_HALF_HEIGHT: f32 = 1.0; // capsule: radius 0.5 + length 1.0

// ---------- components & resources ----------
#[derive(Component)]
struct Player {
    vel_y: f32,
}
#[derive(Component)]
struct MainCam;
#[derive(Component)]
struct NoobPart;
#[derive(Component)]
struct ConsolePanel;
#[derive(Component)]
struct ConsoleText;
#[derive(Component)]
struct ConsoleButton;
#[derive(Component)]
struct ConsoleLabel;

#[derive(Resource, Default)]
struct Hud {
    open: bool,
    fps: f32,
}

// ---------- in-app console (captures the game's log messages) ----------
static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn push_log(line: String) {
    if let Ok(mut l) = LOGS.lock() {
        l.push(line.chars().take(200).collect());
        let n = l.len();
        if n > 300 {
            l.drain(0..n - 300);
        }
    }
}

struct MsgVisitor(String);
impl tracing::field::Visit for MsgVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

struct ConsoleLayer;
impl<S: Subscriber> Layer<S> for ConsoleLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let mut v = MsgVisitor(String::new());
        event.record(&mut v);
        let m = event.metadata();
        push_log(format!("[{}] {}", m.level(), v.0));
    }
}

fn console_layer(_app: &mut App) -> Option<BoxedLayer> {
    Some(Box::new(ConsoleLayer))
}
#[derive(Component)]
struct Sky;
#[derive(Component)]
struct JoyBase;
#[derive(Component)]
struct JoyKnob;
#[derive(Component)]
struct JumpButton;

#[derive(Resource)]
struct LoginState {
    entering: bool,
    text: String,
}
#[derive(Component)]
struct LoginRoot;
#[derive(Component)]
struct LoginText;
#[derive(Component, Clone, Copy)]
enum KeyAction {
    Char(char),
    Back,
    Go,
}

fn game_active(l: Res<LoginState>) -> bool {
    !l.entering
}

#[derive(Resource)]
struct AvatarRx(Mutex<mpsc::Receiver<Result<Avatar, String>>>);

#[derive(Resource)]
struct GameTarget(Handle<Image>);

struct BodyColors {
    head: [f32; 3],
    torso: [f32; 3],
    left_arm: [f32; 3],
    right_arm: [f32; 3],
    left_leg: [f32; 3],
    right_leg: [f32; 3],
}
enum Avatar {
    Model(AvatarData),
    Colors(BodyColors),
}

struct Part {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    texture: Option<Vec<u8>>,
    color: [f32; 3],
}
struct AvatarData {
    parts: Vec<Part>,
}

#[derive(Resource, Default)]
struct MoveInput {
    dir: Vec2,
    jump: bool,
}
#[derive(Resource, Default)]
struct Rig {
    yaw: f32,
}
#[derive(Resource, Default)]
struct TouchState {
    joy: Option<u64>,
    joy_center: Vec2,
    look: Option<u64>,
    look_last: Vec2,
}

#[bevy_main]
pub fn main() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        push_log(format!("[PANIC] {info}"));
        prev(info);
    }));
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(RenderPlugin {
                    // Debug/validation layers crash on many Android Vulkan drivers
                    render_creation: RenderCreation::Automatic(WgpuSettings {
                        instance_flags: InstanceFlags::empty(),
                        ..default()
                    }),
                    ..default()
                })
                .set(LogPlugin {
                    custom_layer: console_layer,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        // render at a lower resolution than the screen: big speed-up on phones
                        resolution: WindowResolution::default().with_scale_factor_override(2.0),
                        ..default()
                    }),
                    ..default()
                }),
        )
        .init_resource::<Hud>()
        .init_resource::<MoveInput>()
        .init_resource::<Rig>()
        .init_resource::<TouchState>()
        .insert_resource(AmbientLight {
            color: Color::WHITE,
            brightness: 600.0,
            ..default()
        })
        .insert_resource(LoginState { entering: true, text: String::new() })
        .add_systems(Startup, (setup_world, setup_ui, setup_login, setup_console))
        .add_systems(
            Update,
            (key_buttons, update_login_text, fps_counter, console_button, update_console_ui, fit_render_target),
        )
        .add_systems(
            Update,
            (
                keyboard_mouse_input.run_if(game_active),
                touch_input.run_if(game_active),
                move_player.run_if(game_active),
                follow_camera,
                sky_follow,
                poll_avatar,
            )
                .chain(),
        )
        .run();
}

// ---------- world ----------
fn grid_texture() -> Image {
    // 64x64 Roblox-ish grey plate with darker edge lines (tiles seamlessly)
    let size = 64usize;
    let mut data = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let edge = x < 2 || y < 2;
            let c: [u8; 4] = if edge { [120, 120, 124, 255] } else { [163, 162, 165, 255] };
            data.extend_from_slice(&c);
        }
    }
    let mut img = Image::new(
        Extent3d { width: size as u32, height: size as u32, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        ..ImageSamplerDescriptor::nearest()
    });
    img
}

fn sky_mesh() -> Mesh {
    let mut mesh = Sphere::new(800.0).mesh().uv(48, 24);
    let positions: Vec<[f32; 3]> = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(v)) => v.clone(),
        _ => vec![],
    };
    let horizon = Vec3::new(0.72, 0.85, 0.97);
    let top = Vec3::new(0.20, 0.45, 0.90);
    let colors: Vec<[f32; 4]> = positions
        .iter()
        .map(|p| {
            let t = (p[1] / 800.0).clamp(0.0, 1.0).powf(0.6);
            let c = horizon.lerp(top, t);
            [c.x, c.y, c.z, 1.0]
        })
        .collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh
}

fn setup_world(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    // Baseplate (top surface at y = 0)
    let plate_size = 512.0;
    let grid = images.add(grid_texture());
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(plate_size, 1.0, plate_size))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color_texture: Some(grid),
            // repeat the texture: one tile every 4 units
            uv_transform: Affine2::from_scale(Vec2::splat(plate_size / 4.0)),
            perceptual_roughness: 0.9,
            unlit: true,
            ..default()
        })),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));

    // Spawn pad
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(6.0, 0.2, 6.0))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.64, 0.64, 0.64),
            perceptual_roughness: 0.7,
            ..default()
        })),
        Transform::from_xyz(0.0, 0.1, 0.0),
    ));

    // Player: a classic noob built from boxes (replaced by your avatar if it loads)
    commands
        .spawn((
            Player { vel_y: 0.0 },
            Transform::from_xyz(0.0, 0.2 + PLAYER_HALF_HEIGHT, 0.0),
            Visibility::default(),
        ))
        .with_children(|p| spawn_noob_parts(p, &mut meshes, &mut materials, None));

    // Sun
    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.0,
            shadows_enabled: false,
            ..default()
        },
        Transform::from_xyz(40.0, 80.0, 30.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Camera
    // Render the 3D world into a smaller texture and stretch it over the screen.
    // This is what really reduces the work on weak phone GPUs.
    let mut target = Image::new_fill(
        Extent3d { width: 960, height: 432, depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[0, 0, 0, 255],
        TextureFormat::Bgra8UnormSrgb,
        RenderAssetUsages::default(),
    );
    target.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT;
    let target = images.add(target);
    commands.insert_resource(GameTarget(target.clone()));
    commands.spawn((
        Camera3d::default(),
        Camera {
            target: RenderTarget::Image(target.clone().into()),
            order: -1,
            ..default()
        },
        Tonemapping::None,
        DebandDither::Disabled,
        Msaa::Off,
        MainCam,
        Transform::from_xyz(0.0, 6.0, 12.0),
    ));
    commands.spawn((Camera2d, Msaa::Off)); // draws the UI
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        ImageNode::new(target),
        GlobalZIndex(-10),
    ));

    // Sky dome (gradient, unlit, follows the camera)
    commands.spawn((
        Sky,
        Mesh3d(meshes.add(sky_mesh())),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            unlit: true,
            cull_mode: None, // we're inside the sphere
            ..default()
        })),
        NotShadowCaster,
        NotShadowReceiver,
        NoFrustumCulling,
        Transform::default(),
    ));
}

// ---------- UI ----------
fn setup_ui(mut commands: Commands) {
    // Floating joystick (hidden until you touch the left half)
    commands.spawn((
        JoyBase,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(JOY_RADIUS * 2.0 + 20.0),
            height: Val::Px(JOY_RADIUS * 2.0 + 20.0),
            ..default()
        },
        BorderRadius::MAX,
        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.2)),
        Visibility::Hidden,
    ));
    commands.spawn((
        JoyKnob,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(64.0),
            height: Val::Px(64.0),
            ..default()
        },
        BorderRadius::MAX,
        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.5)),
        Visibility::Hidden,
    ));

    // Jump button (bottom right)
    commands
        .spawn((
            JumpButton,
            Button,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(50.0),
                bottom: Val::Px(40.0),
                width: Val::Px(110.0),
                height: Val::Px(110.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BorderRadius::MAX,
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.35)),
        ))
        .with_child((Text::new("Jump"), TextColor(Color::WHITE)));
}

// ---------- input ----------
fn keyboard_mouse_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    mut input: ResMut<MoveInput>,
    mut rig: ResMut<Rig>,
) {
    let mut d = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) { d.y += 1.0; }
    if keys.pressed(KeyCode::KeyS) { d.y -= 1.0; }
    if keys.pressed(KeyCode::KeyA) { d.x -= 1.0; }
    if keys.pressed(KeyCode::KeyD) { d.x += 1.0; }
    input.dir = d.normalize_or_zero();
    input.jump = keys.pressed(KeyCode::Space);

    if mouse.pressed(MouseButton::Right) {
        rig.yaw -= motion.delta.x * 0.005;
    }
}

fn touch_input(
    touches: Res<Touches>,
    windows: Query<&Window>,
    mut st: ResMut<TouchState>,
    mut input: ResMut<MoveInput>,
    mut rig: ResMut<Rig>,
    jump_q: Query<&Interaction, With<JumpButton>>,
    mut base_q: Query<(&mut Node, &mut Visibility), (With<JoyBase>, Without<JoyKnob>)>,
    mut knob_q: Query<(&mut Node, &mut Visibility), (With<JoyKnob>, Without<JoyBase>)>,
) {
    let Ok(window) = windows.single() else { return };
    let (w, h) = (window.width(), window.height());

    // New touches
    for t in touches.iter_just_pressed() {
        let p = t.position();
        if p.x < w * 0.5 {
            if st.joy.is_none() {
                st.joy = Some(t.id());
                st.joy_center = p;
            }
        } else if st.look.is_none() && !(p.x > w - 200.0 && p.y > h - 200.0) && !(p.x > w - 240.0 && p.y < 90.0) {
            st.look = Some(t.id());
            st.look_last = p;
        }
    }

    // Joystick
    let (mut bn, mut bv) = base_q.single_mut().unwrap();
    let (mut kn, mut kv) = knob_q.single_mut().unwrap();
    let mut touch_dir = None;
    if let Some(id) = st.joy {
        if let Some(t) = touches.get_pressed(id) {
            let delta = (t.position() - st.joy_center).clamp_length_max(JOY_RADIUS);
            touch_dir = Some(Vec2::new(delta.x, -delta.y) / JOY_RADIUS);
            let c = st.joy_center;
            bn.left = Val::Px(c.x - JOY_RADIUS - 10.0);
            bn.top = Val::Px(c.y - JOY_RADIUS - 10.0);
            kn.left = Val::Px(c.x + delta.x - 32.0);
            kn.top = Val::Px(c.y + delta.y - 32.0);
            *bv = Visibility::Inherited;
            *kv = Visibility::Inherited;
        } else {
            st.joy = None;
        }
    }
    if st.joy.is_none() {
        *bv = Visibility::Hidden;
        *kv = Visibility::Hidden;
    }
    if let Some(d) = touch_dir {
        input.dir = d;
    }

    // Camera look (drag on the right half)
    if let Some(id) = st.look {
        if let Some(t) = touches.get_pressed(id) {
            let p = t.position();
            rig.yaw -= (p.x - st.look_last.x) * 0.006;
            st.look_last = p;
        } else {
            st.look = None;
        }
    }

    // Jump button
    if let Ok(i) = jump_q.single() {
        if *i == Interaction::Pressed {
            input.jump = true;
        }
    }
}

// ---------- gameplay ----------
fn move_player(
    time: Res<Time>,
    input: Res<MoveInput>,
    rig: Res<Rig>,
    mut q: Query<(&mut Transform, &mut Player)>,
) {
    let dt = time.delta_secs();
    let Ok((mut tf, mut pl)) = q.single_mut() else { return };

    let rot = Quat::from_rotation_y(rig.yaw);
    let wish = rot * Vec3::new(input.dir.x, 0.0, -input.dir.y);
    tf.translation += wish * WALK_SPEED * dt;
    if wish.length_squared() > 0.001 {
        let target = Quat::from_rotation_y(f32::atan2(-wish.x, -wish.z));
        tf.rotation = tf.rotation.slerp(target, (12.0 * dt).min(1.0));
    }

    let ground = PLAYER_HALF_HEIGHT;
    let grounded = tf.translation.y <= ground + 0.01;
    if grounded && input.jump {
        pl.vel_y = JUMP_SPEED;
    }
    pl.vel_y -= GRAVITY * dt;
    tf.translation.y += pl.vel_y * dt;
    if tf.translation.y < ground {
        tf.translation.y = ground;
        pl.vel_y = 0.0;
    }
}

fn follow_camera(
    rig: Res<Rig>,
    player: Query<&Transform, (With<Player>, Without<MainCam>)>,
    mut cam: Query<&mut Transform, With<MainCam>>,
) {
    let (Ok(p), Ok(mut c)) = (player.single(), cam.single_mut()) else { return };
    let offset = Quat::from_rotation_y(rig.yaw) * Vec3::new(0.0, 5.0, 12.0);
    c.translation = p.translation + offset;
    c.look_at(p.translation + Vec3::Y * 1.5, Vec3::Y);
}

fn sky_follow(
    cam: Query<&Transform, (With<MainCam>, Without<Sky>)>,
    mut sky: Query<&mut Transform, With<Sky>>,
) {
    if let (Ok(c), Ok(mut s)) = (cam.single(), sky.single_mut()) {
        s.translation = c.translation;
    }
}

// ---------- Roblox 3D avatar (unofficial endpoints, best effort) ----------
fn hash_url(hash: &str) -> String {
    let mut i: u32 = 31;
    for b in hash.bytes() {
        i ^= b as u32;
    }
    format!("https://t{}.rbxcdn.com/{}", i % 8, hash)
}

fn snippet(t: &str) -> String {
    t.chars().take(120).collect()
}

fn get_text(c: &reqwest::blocking::Client, url: &str) -> Result<String, String> {
    let r = c.get(url).send().map_err(|e| format!("request failed: {e}"))?;
    let st = r.status();
    let t = r.text().map_err(|e| e.to_string())?;
    if !st.is_success() {
        return Err(format!("HTTP {st} from {url}: {}", snippet(&t)));
    }
    Ok(t)
}
fn get_json(c: &reqwest::blocking::Client, url: &str) -> Result<serde_json::Value, String> {
    let t = get_text(c, url)?;
    serde_json::from_str(&t).map_err(|e| format!("bad JSON ({e}): {}", snippet(&t)))
}

fn parse_floats<const N: usize>(it: &mut std::str::SplitWhitespace<'_>) -> Option<[f32; N]> {
    let mut out = [0f32; N];
    for slot in out.iter_mut() {
        *slot = it.next()?.parse().ok()?;
    }
    Some(out)
}

fn corner(s: &str, nv: usize, nt: usize, nn: usize) -> Option<(usize, Option<usize>, Option<usize>)> {
    let fix = |t: &str, n: usize| -> Option<usize> {
        let i: i64 = t.parse().ok()?;
        let r = if i < 0 { n as i64 + i } else { i - 1 };
        if r >= 0 && (r as usize) < n { Some(r as usize) } else { None }
    };
    let mut p = s.split('/');
    let v = fix(p.next()?, nv)?;
    let t = p.next().and_then(|x| fix(x, nt));
    let n = p.next().and_then(|x| fix(x, nn));
    Some((v, t, n))
}

fn fetch_avatar(username: &str) -> Result<Avatar, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(40))
        .user_agent("Mozilla/5.0 (Linux; Android 13) RobloxAlternative/0.1")
        .build()
        .map_err(|e| e.to_string())?;

    // 1) username -> user id
    let body = serde_json::json!({ "usernames": [username], "excludeBannedUsers": true });
    info!("avatar: looking up user '{username}'");
    let resp = client
        .post("https://users.roblox.com/v1/usernames/users")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .map_err(|e| format!("user lookup failed: {e}"))?;
    let st = resp.status();
    let text = resp.text().map_err(|e| e.to_string())?;
    if !st.is_success() {
        return Err(format!("user lookup HTTP {st}: {}", snippet(&text)));
    }
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("bad JSON ({e}): {}", snippet(&text)))?;
    let id = v["data"][0]["id"].as_u64().ok_or("notfound")?;
    info!("avatar: user id {id}");

    // Try the full 3D model first; if Roblox refuses, fall back to your body colors.
    match fetch_model(&client, id) {
        Ok(m) => return Ok(Avatar::Model(m)),
        Err(e) => warn!("avatar: 3D model unavailable ({e}); trying body colors"),
    }
    fetch_colors(&client, id).map(Avatar::Colors)
}

fn fetch_colors(client: &reqwest::blocking::Client, id: u64) -> Result<BodyColors, String> {
    let v = get_json(client, &format!("https://avatar.roblox.com/v1/users/{id}/avatar"))?;
    let hex = |key: &str| -> Option<[f32; 3]> {
        let s = v["bodyColor3s"][key].as_str()?.trim_start_matches('#');
        if s.len() != 6 {
            return None;
        }
        let n = u32::from_str_radix(s, 16).ok()?;
        Some([
            ((n >> 16) & 255) as f32 / 255.0,
            ((n >> 8) & 255) as f32 / 255.0,
            (n & 255) as f32 / 255.0,
        ])
    };
    let miss = || format!("no body colors in: {}", snippet(&v.to_string()));
    Ok(BodyColors {
        head: hex("headColor3").ok_or_else(miss)?,
        torso: hex("torsoColor3").ok_or_else(miss)?,
        left_arm: hex("leftArmColor3").ok_or_else(miss)?,
        right_arm: hex("rightArmColor3").ok_or_else(miss)?,
        left_leg: hex("leftLegColor3").ok_or_else(miss)?,
        right_leg: hex("rightLegColor3").ok_or_else(miss)?,
    })
}

fn fetch_model(client: &reqwest::blocking::Client, id: u64) -> Result<AvatarData, String> {

    // 2) ask for the 3D avatar (may take a few tries while Roblox renders it)
    let mut meta_url = None;
    for _ in 0..15 {
        let v = get_json(
            &client,
            &format!("https://thumbnails.roblox.com/v1/users/avatar-3d?userId={id}"),
        )?;
        let item = if v["data"][0].is_object() { &v["data"][0] } else { &v };
        info!("avatar: 3D state = {}", item["state"]);
        if item["state"].as_str() == Some("Completed") {
            if let Some(u) = item["imageUrl"].as_str() {
                meta_url = Some(u.to_string());
                break;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let meta = get_json(&client, &meta_url.ok_or("3D avatar not ready")?)?;
    let obj_hash = meta["obj"].as_str().ok_or("no obj in avatar data")?;
    let mtl_hash = meta["mtl"].as_str().ok_or("no mtl in avatar data")?;

    // 3) download model, materials, textures
    let obj = get_text(&client, &hash_url(obj_hash))?;
    let mtl_text = get_text(&client, &hash_url(mtl_hash))?;
    let mut textures: HashMap<String, Vec<u8>> = HashMap::new();
    if let Some(list) = meta["textures"].as_array() {
        for h in list.iter().filter_map(|x| x.as_str()) {
            if let Ok(bytes) = client
                .get(hash_url(h))
                .send()
                .and_then(|r| r.bytes())
            {
                textures.insert(h.to_string(), bytes.to_vec());
            }
        }
    }

    info!(
        "avatar: downloaded obj {} bytes, mtl {} bytes, {} textures",
        obj.len(),
        mtl_text.len(),
        textures.len()
    );

    // 4) parse MTL: name -> (texture file, diffuse color)
    let mut mtl: HashMap<String, (Option<String>, [f32; 3])> = HashMap::new();
    let mut cur_m = String::new();
    for line in mtl_text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("newmtl") => {
                cur_m = it.next().unwrap_or("").to_string();
                mtl.insert(cur_m.clone(), (None, [0.8, 0.8, 0.8]));
            }
            Some("Kd") => {
                if let (Some(c), Some(m)) = (parse_floats::<3>(&mut it), mtl.get_mut(&cur_m)) {
                    m.1 = c;
                }
            }
            Some("map_Kd") => {
                if let (Some(f), Some(m)) = (it.last(), mtl.get_mut(&cur_m)) {
                    m.0 = Some(f.to_string());
                }
            }
            _ => {}
        }
    }

    // 5) parse OBJ into one mesh per material
    type Raw = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>);
    let (mut vs, mut vts, mut vns): (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[f32; 3]>) =
        (vec![], vec![], vec![]);
    let mut parts: HashMap<String, Raw> = HashMap::new();
    let mut order: Vec<String> = vec![];
    let mut cur = String::from("default");
    for line in obj.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                if let Some(f) = parse_floats::<3>(&mut it) { vs.push(f); }
            }
            Some("vt") => {
                if let Some(f) = parse_floats::<2>(&mut it) { vts.push(f); }
            }
            Some("vn") => {
                if let Some(f) = parse_floats::<3>(&mut it) { vns.push(f); }
            }
            Some("usemtl") => cur = it.next().unwrap_or("default").to_string(),
            Some("f") => {
                let cs: Vec<_> = it
                    .filter_map(|c| corner(c, vs.len(), vts.len(), vns.len()))
                    .collect();
                if cs.len() < 3 { continue; }
                if !parts.contains_key(&cur) {
                    order.push(cur.clone());
                }
                let part = parts.entry(cur.clone()).or_default();
                for k in 1..cs.len() - 1 {
                    for c in [cs[0], cs[k], cs[k + 1]] {
                        part.0.push(vs[c.0]);
                        part.1.push(c.2.map(|i| vns[i]).unwrap_or([0.0, 1.0, 0.0]));
                        part.2.push(
                            c.1.map(|i| [vts[i][0], 1.0 - vts[i][1]])
                                .unwrap_or([0.0, 0.0]),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    // 6) normalise: 2 units tall, centred, feet at y = -1 (player centre is 1 above ground),
    //    turned 180 degrees so the avatar faces the way the player walks
    let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
    for raw in parts.values() {
        for p in &raw.0 {
            for k in 0..3 {
                mn[k] = mn[k].min(p[k]);
                mx[k] = mx[k].max(p[k]);
            }
        }
    }
    if mn[1] >= mx[1] {
        return Err("avatar model was empty".into());
    }
    let scale = 2.0 / (mx[1] - mn[1]);
    let (cx, cz) = ((mn[0] + mx[0]) * 0.5, (mn[2] + mx[2]) * 0.5);

    let mut out = vec![];
    for name in order {
        let Some(raw) = parts.remove(&name) else { continue };
        let positions = raw
            .0
            .iter()
            .map(|p| [-(p[0] - cx) * scale, (p[1] - mn[1]) * scale - 1.0, -(p[2] - cz) * scale])
            .collect();
        let normals = raw.1.iter().map(|n| [-n[0], n[1], -n[2]]).collect();
        let m = mtl.get(&name);
        let texture = m.and_then(|m| m.0.as_ref()).and_then(|f| {
            let base = f.rsplit('/').next().unwrap_or(f);
            let stem = base.split('.').next().unwrap_or(base);
            textures.get(stem).or_else(|| textures.get(base)).cloned()
        });
        out.push(Part {
            positions,
            normals,
            uvs: raw.2,
            texture,
            color: m.map(|m| m.1).unwrap_or([0.8, 0.8, 0.8]),
        });
    }
    if out.is_empty() {
        return Err("avatar model had no faces".into());
    }
    info!("avatar: built {} mesh parts", out.len());
    Ok(AvatarData { parts: out })
}

fn spawn_fetch(commands: &mut Commands, username: String) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| fetch_avatar(&username))
            .unwrap_or_else(|_| Err("avatar loader panicked".to_string()));
        let _ = tx.send(r);
    });
    commands.insert_resource(AvatarRx(Mutex::new(rx)));
}

// ---------- username screen with on-screen keyboard ----------
fn setup_login(mut commands: Commands) {
    spawn_login(&mut commands);
}

fn key(parent: &mut ChildSpawnerCommands, action: KeyAction, label: &str, width_vw: f32) {
    parent
        .spawn((
            Button,
            action,
            Node {
                width: Val::Vw(width_vw),
                height: Val::Vh(12.0),
                margin: UiRect::all(Val::Px(3.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.25, 0.28, 0.35)),
            BorderRadius::all(Val::Px(6.0)),
        ))
        .with_child((Text::new(label), TextColor(Color::WHITE)));
}

fn spawn_login(commands: &mut Commands) {
    commands
        .spawn((
            LoginRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.07, 0.12, 0.94)),
            GlobalZIndex(10),
        ))
        .with_children(|p| {
            p.spawn((Text::new("Enter your Roblox username"), TextColor(Color::WHITE)));
            p.spawn((
                LoginText,
                Text::new("|"),
                TextColor(Color::srgb(0.6, 0.85, 1.0)),
                Node { margin: UiRect::all(Val::Px(16.0)), ..default() },
            ));
            for row in ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm_"] {
                p.spawn(Node { flex_direction: FlexDirection::Row, ..default() })
                    .with_children(|r| {
                        for c in row.chars() {
                            key(r, KeyAction::Char(c), &c.to_string(), 6.0);
                        }
                    });
            }
            p.spawn(Node { flex_direction: FlexDirection::Row, ..default() })
                .with_children(|r| {
                    key(r, KeyAction::Back, "<-", 14.0);
                    key(r, KeyAction::Go, "GO", 20.0);
                });
        });
}

fn key_buttons(
    mut commands: Commands,
    mut state: ResMut<LoginState>,
    keys: Query<(&Interaction, &KeyAction), Changed<Interaction>>,
    root: Query<Entity, With<LoginRoot>>,
) {
    for (i, k) in &keys {
        if *i != Interaction::Pressed || !state.entering {
            continue;
        }
        match k {
            KeyAction::Char(c) => {
                if state.text.len() < 20 {
                    state.text.push(*c);
                }
            }
            KeyAction::Back => {
                state.text.pop();
            }
            KeyAction::Go => {
                if state.text.len() >= 3 {
                    state.entering = false;
                    for e in &root {
                        commands.entity(e).despawn();
                    }
                    spawn_fetch(&mut commands, state.text.clone());
                }
            }
        }
    }
}

fn update_login_text(state: Res<LoginState>, mut q: Query<&mut Text, With<LoginText>>) {
    if !state.is_changed() {
        return;
    }
    for mut t in &mut q {
        t.0 = format!("{}|", state.text);
    }
}

fn poll_avatar(
    mut commands: Commands,
    rx: Option<Res<AvatarRx>>,
    mut state: ResMut<LoginState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    player: Query<Entity, With<Player>>,
    noob: Query<Entity, With<NoobPart>>,
) {
    let Some(rx) = rx else { return };
    let received = rx.0.lock().unwrap().try_recv();
    let result = match received {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(mpsc::TryRecvError::Disconnected) => {
            warn!("avatar loader ended unexpectedly");
            commands.remove_resource::<AvatarRx>();
            return;
        }
    };
    commands.remove_resource::<AvatarRx>();
    match result {
        Ok(Avatar::Colors(c)) => {
            let Ok(player) = player.single() else { return };
            for e in &noob {
                commands.entity(e).despawn();
            }
            commands.entity(player).with_children(|p| {
                spawn_noob_parts(p, &mut meshes, &mut materials, Some(&c))
            });
            info!("avatar: showing a noob in your body colors (3D model unavailable)");
        }
        Ok(Avatar::Model(data)) => {
            let Ok(player) = player.single() else { return };
            // swap the noob for the real avatar
            for e in &noob {
                commands.entity(e).despawn();
            }
            info!("avatar: showing your avatar");
            for part in data.parts {
                let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, part.positions);
                mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, part.normals);
                mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, part.uvs);
                let mut mat = StandardMaterial {
                    base_color: Color::srgb(part.color[0], part.color[1], part.color[2]),
                    cull_mode: None,
                    perceptual_roughness: 0.9,
                    ..default()
                };
                if let Some(bytes) = part.texture {
                    if let Ok(img) = Image::from_buffer(
                        &bytes,
                        ImageType::Extension("png"),
                        CompressedImageFormats::NONE,
                        true,
                        ImageSampler::default(),
                        RenderAssetUsages::default(),
                    ) {
                        mat.base_color_texture = Some(images.add(img));
                        mat.base_color = Color::WHITE;
                        mat.alpha_mode = AlphaMode::Mask(0.5);
                    }
                }
                let child = commands
                    .spawn((
                        Mesh3d(meshes.add(mesh)),
                        MeshMaterial3d(materials.add(mat)),
                        Transform::default(),
                    ))
                    .id();
                commands.entity(player).add_child(child);
            }
        }
        Err(e) => {
            warn!("avatar load failed: {e}");
            if e == "notfound" {
                state.entering = true; // unknown username: ask again
                spawn_login(&mut commands);
            }
            // any other error: keep playing as the noob
        }
    }
}

// ---------- noob character ----------
fn spawn_noob_parts(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    mats: &mut Assets<StandardMaterial>,
    colors: Option<&BodyColors>,
) {
    let mut part = |size: Vec3, pos: Vec3, color: Color| {
        p.spawn((
            NoobPart,
            Mesh3d(meshes.add(Cuboid::new(size.x, size.y, size.z))),
            MeshMaterial3d(mats.add(StandardMaterial {
                base_color: color,
                perceptual_roughness: 0.8,
                ..default()
            })),
            Transform::from_translation(pos),
        ));
    };
    let col = |v: [f32; 3]| Color::srgb(v[0], v[1], v[2]);
    let yellow = Color::srgb(0.96, 0.80, 0.19);
    let blue = Color::srgb(0.05, 0.41, 0.67);
    let green = Color::srgb(0.29, 0.59, 0.29);
    let (c_head, c_torso, c_larm, c_rarm, c_lleg, c_rleg) = match colors {
        Some(c) => (
            col(c.head),
            col(c.torso),
            col(c.left_arm),
            col(c.right_arm),
            col(c.left_leg),
            col(c.right_leg),
        ),
        None => (yellow, blue, yellow, yellow, green, green),
    };
    let black = Color::BLACK;
    // feet are at y = -1, head top at y = +1
    part(Vec3::new(0.4, 0.8, 0.4), Vec3::new(-0.2, -0.6, 0.0), c_lleg); // legs
    part(Vec3::new(0.4, 0.8, 0.4), Vec3::new(0.2, -0.6, 0.0), c_rleg);
    part(Vec3::new(0.8, 0.8, 0.4), Vec3::new(0.0, 0.2, 0.0), c_torso); // torso
    part(Vec3::new(0.4, 0.8, 0.4), Vec3::new(-0.6, 0.2, 0.0), c_larm); // arms
    part(Vec3::new(0.4, 0.8, 0.4), Vec3::new(0.6, 0.2, 0.0), c_rarm);
    part(Vec3::new(0.4, 0.4, 0.4), Vec3::new(0.0, 0.8, 0.0), c_head); // head
    part(Vec3::new(0.05, 0.07, 0.01), Vec3::new(-0.09, 0.85, -0.205), black); // face
    part(Vec3::new(0.05, 0.07, 0.01), Vec3::new(0.09, 0.85, -0.205), black);
    part(Vec3::new(0.16, 0.025, 0.01), Vec3::new(0.0, 0.73, -0.205), black);
}

// ---------- console + fps ----------
fn setup_console(mut commands: Commands) {
    commands
        .spawn((
            ConsolePanel,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(4.0),
                top: Val::Px(48.0),
                width: Val::Percent(92.0),
                height: Val::Percent(78.0),
                padding: UiRect::all(Val::Px(10.0)),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.88)),
            GlobalZIndex(20),
            Visibility::Hidden,
        ))
        .with_child((
            ConsoleText,
            Text::new(""),
            TextFont { font_size: 14.0, ..default() },
            TextColor(Color::srgb(0.8, 1.0, 0.8)),
        ));
    commands
        .spawn((
            ConsoleButton,
            Button,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(10.0),
                top: Val::Px(8.0),
                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            BorderRadius::all(Val::Px(8.0)),
            GlobalZIndex(21),
        ))
        .with_child((
            ConsoleLabel,
            Text::new("Console"),
            TextFont { font_size: 15.0, ..default() },
            TextColor(Color::WHITE),
        ));
}

fn fps_counter(time: Res<Time>, mut hud: ResMut<Hud>) {
    let dt = time.delta_secs();
    if dt > 0.0 {
        hud.fps = if hud.fps == 0.0 { 1.0 / dt } else { hud.fps * 0.95 + (1.0 / dt) * 0.05 };
    }
}

fn console_button(
    mut hud: ResMut<Hud>,
    button: Query<&Interaction, (Changed<Interaction>, With<ConsoleButton>)>,
    mut panel: Query<&mut Visibility, With<ConsolePanel>>,
) {
    for i in &button {
        if *i == Interaction::Pressed {
            hud.open = !hud.open;
            if let Ok(mut v) = panel.single_mut() {
                *v = if hud.open { Visibility::Inherited } else { Visibility::Hidden };
            }
        }
    }
}

fn update_console_ui(
    time: Res<Time>,
    hud: Res<Hud>,
    mut acc: Local<f32>,
    mut body: Query<&mut Text, (With<ConsoleText>, Without<ConsoleLabel>)>,
    mut label: Query<&mut Text, (With<ConsoleLabel>, Without<ConsoleText>)>,
) {
    *acc += time.delta_secs();
    if *acc < 0.4 {
        return;
    }
    *acc = 0.0;
    if let Ok(mut l) = label.single_mut() {
        l.0 = format!("Console  {:.0} fps", hud.fps);
    }
    if hud.open {
        if let (Ok(mut t), Ok(logs)) = (body.single_mut(), LOGS.lock()) {
            let start = logs.len().saturating_sub(16);
            let lines: Vec<String> = logs[start..]
                .iter()
                .map(|l| l.chars().take(110).collect())
                .collect();
            t.0 = lines.join("\n");
        }
    }
}

// keep the low-res render texture the same shape as the screen
fn fit_render_target(
    windows: Query<&Window>,
    target: Res<GameTarget>,
    mut images: ResMut<Assets<Image>>,
    mut last: Local<(u32, u32)>,
) {
    let Ok(w) = windows.single() else { return };
    let (pw, ph) = (w.physical_width() as f32, w.physical_height() as f32);
    if pw < 2.0 || ph < 2.0 {
        return;
    }
    let h = ((ph * 0.5).clamp(240.0, 540.0) as u32) & !1;
    let wd = ((h as f32 * pw / ph) as u32) & !1;
    if (wd, h) == *last {
        return;
    }
    *last = (wd, h);
    if let Some(img) = images.get_mut(&target.0) {
        img.resize(Extent3d { width: wd, height: h, depth_or_array_layers: 1 });
        info!("render size set to {wd}x{h}");
    }
}
