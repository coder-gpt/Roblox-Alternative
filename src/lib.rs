use bevy::image::{
    CompressedImageFormats, ImageAddressMode, ImageSampler, ImageSamplerDescriptor, ImageType,
};
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::math::Affine2;
use bevy::pbr::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::render::mesh::VertexAttributeValues;
use bevy::render::render_asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::settings::{InstanceFlags, RenderCreation, WgpuSettings};
use bevy::render::RenderPlugin;
use std::sync::{mpsc, Mutex};

const JOY_RADIUS: f32 = 60.0;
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
struct AvatarRx(Mutex<mpsc::Receiver<Result<Vec<u8>, String>>>);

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
    App::new()
        .add_plugins(DefaultPlugins.set(RenderPlugin {
            // Debug/validation layers crash on many Android Vulkan drivers
            render_creation: RenderCreation::Automatic(WgpuSettings {
                instance_flags: InstanceFlags::empty(),
                ..default()
            }),
            ..default()
        }))
        .init_resource::<MoveInput>()
        .init_resource::<Rig>()
        .init_resource::<TouchState>()
        .insert_resource(AmbientLight {
            color: Color::WHITE,
            brightness: 600.0,
            ..default()
        })
        .insert_resource(LoginState { entering: true, text: String::new() })
        .add_systems(Startup, (setup_world, setup_ui, setup_login))
        .add_systems(Update, (key_buttons, update_login_text))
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

    // Player (placeholder capsule; swap for the avatar later)
    commands.spawn((
        Player { vel_y: 0.0 },
        Mesh3d(meshes.add(Capsule3d::new(0.5, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.1, 0.5, 0.9))),
        Transform::from_xyz(0.0, 0.2 + PLAYER_HALF_HEIGHT, 0.0),
    ));

    // Sun
    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.0,
            shadows_enabled: true,
            ..default()
        },
        Transform::from_xyz(40.0, 80.0, 30.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Camera
    commands.spawn((Camera3d::default(), MainCam, Transform::from_xyz(0.0, 6.0, 12.0)));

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
            width: Val::Px(56.0),
            height: Val::Px(56.0),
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
                right: Val::Px(40.0),
                bottom: Val::Px(40.0),
                width: Val::Px(90.0),
                height: Val::Px(90.0),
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
        } else if st.look.is_none() && !(p.x > w - 180.0 && p.y > h - 180.0) {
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
            kn.left = Val::Px(c.x + delta.x - 28.0);
            kn.top = Val::Px(c.y + delta.y - 28.0);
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

// ---------- Roblox avatar (public APIs, no login needed) ----------
fn fetch_avatar(username: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let client = reqwest::blocking::Client::new();

    // 1) username -> user id
    let body = serde_json::json!({ "usernames": [username], "excludeBannedUsers": true });
    let text = client
        .post("https://users.roblox.com/v1/usernames/users")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()?
        .text()?;
    let v: serde_json::Value = serde_json::from_str(&text)?;
    let id = v["data"][0]["id"].as_u64().ok_or("username not found")?;

    // 2) user id -> avatar image url
    let url = format!(
        "https://thumbnails.roblox.com/v1/users/avatar?userIds={id}&size=420x420&format=Png&isCircular=false"
    );
    let text = client.get(url).send()?.text()?;
    let v: serde_json::Value = serde_json::from_str(&text)?;
    let img_url = v["data"][0]["imageUrl"].as_str().ok_or("avatar not ready")?;

    // 3) download the PNG
    Ok(client.get(img_url).send()?.bytes()?.to_vec())
}

fn spawn_fetch(commands: &mut Commands, username: String) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(fetch_avatar(&username).map_err(|e| e.to_string()));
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
                height: Val::Vw(10.0),
                margin: UiRect::all(Val::Vw(0.5)),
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
                            key(r, KeyAction::Char(c), &c.to_string(), 8.6);
                        }
                    });
            }
            p.spawn(Node { flex_direction: FlexDirection::Row, ..default() })
                .with_children(|r| {
                    key(r, KeyAction::Back, "<-", 22.0);
                    key(r, KeyAction::Go, "GO", 30.0);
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
    mut images: ResMut<Assets<Image>>,
) {
    let Some(rx) = rx else { return };
    let Ok(result) = rx.0.lock().unwrap().try_recv() else { return };
    match result {
        Ok(bytes) => {
            match Image::from_buffer(
                &bytes,
                ImageType::Extension("png"),
                CompressedImageFormats::NONE,
                true,
                ImageSampler::default(),
                RenderAssetUsages::default(),
            ) {
                Ok(img) => {
                    let handle = images.add(img);
                    commands.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            top: Val::Px(40.0),
                            left: Val::Px(12.0),
                            width: Val::Px(120.0),
                            height: Val::Px(120.0),
                            ..default()
                        },
                        ImageNode::new(handle),
                    ));
                }
                Err(e) => warn!("avatar decode failed: {e}"),
            }
        }
        Err(e) => {
            warn!("avatar fetch failed: {e}");
            state.entering = true; // username not found / network error: ask again
            spawn_login(&mut commands);
        }
    }
}
