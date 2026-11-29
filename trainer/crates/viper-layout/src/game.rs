//! Xbox Series `game_scarlett_master.exe` 1.0.2.1: the addresses, signatures and struct offsets
//! VIper uses.
//!
//! Every function or data reference is a [`Site`]: an RVA plus the first bytes expected there. Data
//! globals are pinned through an instruction that references them (`*_READ` sites), so a different
//! build is caught even when only data moved.
//!
//! Behaviour that still needs confirming in the game (as opposed to in the binary) is noted on
//! the entries concerned; see also `docs/architecture.md`.

use crate::{Build, Hook, HookKind, Redirect, Site, VtableSlot};

macro_rules! site {
    ($(#[$m:meta])* $name:ident, $rva:literal, [$($b:literal)*]) => {
        $(#[$m])*
        pub const $name: Site = Site { name: stringify!($name), rva: $rva, bytes: &[$($b),*] };
    };
}

pub const TIMESTAMP: u32 = 0x6AF7_83D4;
pub const SIZE_OF_IMAGE: u32 = 0x0B06_D000;
pub const PREFERRED_BASE: u64 = 0x1_4000_0000;

// =================================================================================================
// The cheat-input handler (where VIper runs trainer actions) and the keyboard
// =================================================================================================

site!(
    /// `void Cheat_ProcessPadInput(void)`: the game's cheat-input handler. It turns newly pressed pad
    /// buttons into cheat-sequence characters; the game runs it as a job each time it handles input.
    /// VIper hooks it to run trainer actions: [`INPUT_DISPATCH`] detours its prologue
    /// (`push rsi; push rdi; push rbx; sub rsp, 0x30`, 7 position-independent bytes), so the
    /// runtime's hook entry runs first and the handler then runs unchanged.
    ///
    /// **To confirm in the game:** which thread runs this job. The effects the handler triggers are
    /// deferred to the main thread, which suggests a worker thread; the runtime therefore runs
    /// actions only on the thread it first saw (see `viper::runtime`).
    CHEAT_PROCESS_PAD_INPUT, 0x01BA_E8B0, [0x56 0x57 0x53 0x48 0x83 0xec 0x30 0x8b 0x35 0x93 0x56 0xe0 0x08 0xb1 0x01 0x83 0xce 0x08 0xe8 0x49 0xea 0x40 0x03]);

/// The hook the patcher installs.
pub const INPUT_DISPATCH: Hook = Hook {
    site: CHEAT_PROCESS_PAD_INPUT,
    kind: HookKind::Prologue { len: 7 },
};

site!(
    /// In `Keyboard_GetInputSource`: `mov ecx, [rip+X]; lea r9, [rip+Y]`, X = [`KEYBOARD_CURRENT`],
    /// Y = [`KEYBOARD_STATE`].
    KEYBOARD_STATE_READ, 0x0523_99C1, [0x8b 0x0d 0x21 0x81 0x87 0x04 0x4c 0x8d 0x0d 0x1a 0x7e 0x87 0x04]);
/// The keyboard table: two 256-byte buffers indexed by Windows virtual-key code; `0x80` = down.
/// The game's keyboard update fills the inactive buffer from GameInput readings, then flips
/// [`KEYBOARD_CURRENT`]. Left/right modifier keys appear under their own codes (`VK_LSHIFT`...).
///
/// **To confirm in the game:** that the platform delivers GameInput keyboard readings (otherwise the
/// table stays zero and no hotkey fires).
pub const KEYBOARD_STATE: u32 = 0x09AB_17E8;
/// u32 index (0/1) of the current buffer in [`KEYBOARD_STATE`].
pub const KEYBOARD_CURRENT: u32 = 0x09AB_1AE8;
pub const KEYBOARD_BUFFER: usize = 256;
pub const KEY_DOWN: u8 = 0x80;

// =================================================================================================
// Local player, entities, pools
// =================================================================================================

site!(
    /// `FindPlayerPed`: `mov rax, [rip+X]` where X ([`LOCAL_PLAYER_PED`]) holds the local `CPed*`.
    FIND_PLAYER_PED, 0x004B_0330, [0x84 0xc9 0x75 0x08 0x48 0x8b 0x05 0xfd 0x6a 0x6a 0x0a 0xc3]);
pub const LOCAL_PLAYER_PED: u32 = 0x0AB5_6E38;

site!(
    /// `CPed* PedFromEntityId(u32)`: reads the ped pool object pointer ([`PED_POOL`]).
    PED_FROM_ID, 0x0082_65C0, [0x48 0x8b 0x15 0x51 0x03 0x39 0x0a 0x89 0xc8 0x25 0xff 0xff 0x01 0x00 0x0f 0xaf 0x42 0x08 0x48 0x03 0x02 0xc3]);
pub const PED_POOL: u32 = 0x0ABB_6918;

site!(
    /// `CVehicle* VehicleFromEntityId(u32)`: generation-checked lookup in the vehicle pool
    /// ([`VEHICLE_POOL`]).
    VEHICLE_FROM_ID, 0x00BC_0170, [0x81 0xf9 0xff 0xff 0x01 0x00 0x75 0x03 0x31 0xc0 0xc3 0x48 0x8b 0x15 0x46 0xe7 0xff 0x09]);
pub const VEHICLE_POOL: u32 = 0x0ABB_E8C8;

site!(
    /// `u64 VehicleModels_HashAt(u32 n)`, the model hash of the n-th vehicle model:
    /// `mov rdx, [rip+X]` where X ([`VEHICLE_MODEL_POOL`]) holds the vehicle model pool.
    VEHICLE_MODEL_HASH_AT, 0x04AA_C670, [0x56 0x57 0x48 0x8b 0x15 0xc7 0xd5 0xa0 0x05 0x31 0xc0 0x39 0x4a 0x10 0x76 0x7a 0x44 0x8b 0x42 0x0c 0x45 0x85 0xc0 0x74]);
/// The pool of every vehicle model the game defines, loaded or not (the [`pool`] layout; each slot
/// is a vehicle model info, which is also its archetype).
pub const VEHICLE_MODEL_POOL: u32 = 0x0A4B_9C40;

/// Vehicle model info (an archetype; see [`archetype`] for the hash and type).
pub mod vehicle_model {
    /// u32 text label of the display name (`gameName`), as shown when entering the vehicle.
    pub const NAME_LABEL: usize = 0x118;
    /// u32 text label of the manufacturer (`vehicleMakeName`).
    pub const MAKE_LABEL: usize = 0x11C;
}

site!(
    /// `const char* Text_GetString(u32 label, bool emptyIfMissing)`: the UTF-8 text for a label in
    /// the player's language, from the loaded text blocks. Takes its own lock; copy the result at
    /// once (a block can unload).
    TEXT_GET_STRING, 0x010F_BF80, [0x48 0x83 0xec 0x28 0x41 0x89 0xd0 0x89 0xca 0x48 0x8d 0x4c 0x24 0x20 0x48 0xb8 0x00 0x00 0x00 0x00 0xff 0xff 0xff 0xff]);

// =================================================================================================
// The game's UI (Scaleform): showing a mod's own movie, drawn by the game's UI pass
// =================================================================================================

/// The Scaleform movie store object (a game global). Checked at run time through its vtable.
pub const SCALEFORM_STORE: u32 = 0x0AB4_2F70;
pub const SCALEFORM_STORE_VTABLE: u32 = 0x0656_89A0;
pub mod scaleform_store {
    /// `u32` index base of the store's slots in the streaming module table.
    pub const MODULE_BASE: usize = 8;
    /// The movie loader (`*(store + LOADER)`): loader impl at +8, its flags at +24.
    pub const LOADER: usize = 184;
    pub const LOADER_IMPL: usize = 8;
    pub const LOADER_FLAGS: usize = 24;
    /// In a store entry: the MovieDef.
    pub const ENTRY_MOVIE_DEF: usize = 8;
    /// Slot index bits of a slot id.
    pub const SLOT_INDEX_MASK: u32 = 0x3F_FFFF;
    /// A movie reference's request word with these bits set reads as "loaded" without streaming.
    pub const REQUEST_LOADED: u32 = 0x5000_0000;
}
site!(
    /// `MovieDef* GFxLoaderImpl_CreateMovieByUrl(LoaderImpl*, u32 flags, const char* url)`; accepts
    /// `memory:$<ptr>,<len>,0:<name>` URLs (uncompressed SWF/GFX).
    GFX_CREATE_MOVIE, 0x05A9_9D30, [0x4d 0x85 0xc0 0x74 0x1d 0x41 0x80 0x38 0x00 0x74 0x17 0x48 0x85 0xc9 0x74 0x12 0x89 0xd0 0x4c 0x89 0xc2 0x0d 0x01 0x00]);
site!(
    /// `char* MemoryUrl_Format(char* out, u32 outSize, const void* data, i32 len, u8 flag, const char* name)`:
    /// formats `memory:$%p,%d,%d:%s` the way the game's movie store does (flag 0).
    MEMORY_URL, 0x014E_7EB0, [0x41 0x57 0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x38 0x4c 0x8b 0xbc 0x24 0x98 0x00 0x00 0x00 0x40 0x8a 0xac 0x24]);
site!(
    /// `u32* ScaleformStore_AddSlot(store, u32* outSlot, u32 nameHash, u64 0)` (store vtable slot 28).
    SCALEFORM_STORE_ADD_SLOT, 0x0198_D1D0, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x4c 0x89 0xce 0x48 0x89 0xd7 0x48 0x89 0xcb 0xe8 0x2b 0x00 0x00 0x00 0x8b 0x17 0x48]);
site!(
    /// `Entry* ScaleformStore_GetEntry(store, u32 slot)`.
    SCALEFORM_STORE_ENTRY, 0x0003_B530, [0x81 0xe2 0xff 0xff 0x3f 0x00 0x41 0xb8 0xff 0xff 0xff 0xff 0x48 0x8b 0x41 0x60 0x81 0xfa 0xff 0xff 0x3f 0x00 0x44 0x0f]);
site!(
    /// `u32 atHash32_NsRegister(u32 namespace, const char*)`; movie names use namespace 1.
    HASH32_NS, 0x04FC_1290, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x68 0xc5 0xf9 0x7f 0x74 0x24 0x50 0x49 0x89]);
site!(
    /// `void* GameAlloc(usize size)` (16-aligned; free with [`GAME_FREE`]).
    GAME_ALLOC, 0x04F9_7130, [0xba 0x10 0x00 0x00 0x00 0xe9 0x36 0x50 0xe0 0xff]);
site!(
    /// `View* SfMovieView_ctor(View* mem, const RefPair* {MovieRef*, 0}, const ViewParams*)`.
    SF_MOVIE_VIEW_CTOR, 0x0059_D520, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x48 0x8d 0x05 0xd2 0xb3 0xfc 0x05 0x48 0xc7 0x41 0x08 0xff 0xff 0xff 0xff 0xc7 0x41]);
pub mod movie_view {
    pub const SIZE: usize = 4352;
    /// `u32` state: 1 once the movie has run its first frame (ActionScript calls only then).
    pub const STATE: usize = 208;
    pub const STATE_READY: u32 = 1;
    /// `*(*(view + MOVIE) + ROOT)` is the ActionScript root object.
    pub const MOVIE: usize = 192;
    pub const ROOT: usize = 24;
    /// The root's vtable slot of `bool Invoke(root, const char* path, Value* result, const Value* args, u32 n)`.
    pub const VT_INVOKE: usize = 456;
    /// View request: float pos[4], size[2], scaled size[2], u32 hash, flags, 0, 1, 1. The game
    /// fills both sizes with its UI resolution and sets [`PARAMS_FLAG_SIZED`] when it is not zero
    /// (`0x530e0b7`); a view asked for at size 0 is advanced but covers no pixels.
    pub const PARAMS_SIZE: usize = 52;
    pub const PARAMS_POS: usize = 0;
    pub const PARAMS_EXTENT: usize = 16;
    pub const PARAMS_SCALED_EXTENT: usize = 24;
    pub const PARAMS_HASH: usize = 32;
    pub const PARAMS_FLAGS_AT: usize = 36;
    pub const PARAMS_FLAGS: u32 = 6;
    pub const PARAMS_FLAG_SIZED: u32 = 0x80;
    /// `f32 [2]`: the size a view was asked for (the request's `size`). Every view the game
    /// makes holds its UI resolution here (3840 x 2160 on the Series X path).
    pub const EXTENT: usize = 0xa0;
    /// GFx value: two all-ones qwords, object interface (0), u32 type, data.
    pub const VALUE_SIZE: usize = 48;
    pub const VALUE_NULL: u32 = 1;
    pub const VALUE_BOOL: u32 = 2;
    pub const VALUE_INT: u32 = 3;
    pub const VALUE_STRING: u32 = 6;
}
site!(
    /// `void UIScene_ctor(Scene* mem, ctx, const u32* id, u8 kind)`; kind 2 = drawn by the layer passes.
    UI_SCENE_CTOR, 0x01CB_FCD0, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x38 0x48 0x8d 0x05 0xf0 0xf8 0x64 0x04 0x48 0xc7 0x41 0x08 0xff 0xff 0xff 0xff]);
site!(
    /// `bool UISceneMgr_AddScene(mgr, scene)`: appended scenes are advanced and drawn every frame.
    UI_SCENE_ADD, 0x01B1_7990, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x58 0xc5 0xf9 0x7f 0x74 0x24 0x40 0x48 0x8d]);
site!(
    /// `Scene* UISceneMgr_FindSceneById(mgr, u32 id)`: `mgr + UI_SCENE_MGR_NONE` if there's none.
    UI_SCENE_FIND, 0x05A3_5620, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0xcf 0x8b 0x49 0x08 0x41 0x89 0xd0 0x48 0x8b 0x77 0x10 0x48 0x89 0xf2 0xe8 0xe5]);
site!(
    /// `void UIScene_SetMovieView(scene, view)` (under the scene's lock).
    UI_SCENE_SET_VIEW, 0x0059_CAB0, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0x91 0x28 0x13 0x00 0x00 0x48 0x85 0xd2 0x74 0x3d 0x48 0x8b 0x41 0x08 0x48 0x83]);
site!(
    /// `void UISceneMgr_DestroySceneById(u32 id)`: `mov rsi, [rip+X]` where X ([`UI_SCENE_MGR`]) holds
    /// the UI scene manager.
    UI_SCENE_DESTROY, 0x0404_2C90, [0x56 0x48 0x83 0xec 0x30 0x48 0x8b 0x35 0x04 0x7f 0x95 0x05 0x48 0x85 0xf6 0x75 0x06]);
pub const UI_SCENE_MGR: u32 = 0x0999_ABA0;
site!(
    /// `SfMovieComponent* SfMovieComponent_ctor(comp)`: a 208-byte movie component, the thing the
    /// game actually draws. A UI scene only advances and captures its view; each frame the game
    /// draws, in order, the components registered with [`MOVIE_DRAW_REGISTER`].
    MOVIE_COMPONENT_CTOR, 0x019C_36E0, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0xce 0xe8 0xe2 0x00 0x00 0x00 0x48 0x8d 0x05 0xab 0x18 0x7f 0x04 0x48 0x8d 0x0d]);
site!(
    /// `void SfMovieDraw_Register(comp, u8 0)`: adds a movie component to the draw list (takes the
    /// list's lock itself).
    MOVIE_DRAW_REGISTER, 0x0102_D7C0, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x38 0x48 0x89 0xce 0x48 0x8d 0x0d 0xb5 0x9e 0x4c 0x06 0x89 0xd3 0xe8 0x66 0x73]);
site!(
    /// `void SfMovieDraw_Unregister(comp)`.
    MOVIE_DRAW_UNREGISTER, 0x0102_D8E0, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0xce 0x48 0x8d 0x0d 0x98 0x9d 0x4c 0x06 0xe8 0x4b 0x72 0xfd 0xfe 0x8b 0x3d 0xb1]);
pub mod movie_component {
    pub const SIZE: usize = 208;
    /// `i32` draw order: the list is drawn in ascending order; the game's menus stay below about
    /// 1 000 012. The sort subtracts orders, so keep it well below 2^31.
    pub const ORDER: usize = 88;
    pub const ORDER_ON_TOP: i32 = 0x4000_0000;
    /// The movie view it draws, and its controller (none).
    pub const VIEW: usize = 120;
    pub const CTRL: usize = 128;
    /// `u32` mode (2, as the game's), then three flag bytes that stay 0 (+207 set would draw a
    /// different capture).
    pub const MODE: usize = 200;
    pub const MODE_VALUE: u32 = 2;
    pub const FLAGS: usize = 205;
}
site!(
    /// `void Lock_Enter(lock)`: a recursive lock; the UI scene manager's is at `mgr + MGR_LOCK`,
    /// held by the game while it queues scenes.
    LOCK_ENTER, 0x0000_4B40, [0x41 0x57 0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x28 0x8b 0x69 0x1c 0x48 0x8b 0x19 0x65 0x48 0x8b 0x04 0x25 0x58]);
site!(
    /// `void Lock_Leave(lock)`.
    LOCK_LEAVE, 0x04D9_DAB0, [0x48 0x8b 0x01 0xff 0x49 0x10 0x75 0x2a 0x49 0xb8 0x00 0x00 0x00 0x00 0xff 0xff 0xff 0xff 0x44 0x8d 0x48 0xff 0x48 0x89]);
pub mod ui_scene {
    pub const SIZE: usize = 4944;
    /// In the manager: the context `UIScene_ctor` takes, and the "no such scene" sentinel offset.
    pub const MGR_CTX: usize = 5112;
    pub const MGR_NONE: usize = 168;
    /// The manager's lock (see [`super::LOCK_ENTER`]).
    pub const MGR_LOCK: usize = 0x1420;
    /// In the manager: `u32` scene count and the scene pointer array (in draw order), and how many
    /// of them, at the front, are kind 1.
    pub const MGR_SCENE_COUNT: usize = 0x1c;
    pub const MGR_SCENES: usize = 0x20;
    pub const MGR_KIND1_COUNT: usize = 0x1414;
    /// `u32` layer. A UI pass ticks only the scenes whose layer is its own: kind-2 scenes are
    /// ticked by the passes of layers 0, 8, 9 and 10 (`0x56a8970`), kind-1 scenes by passes whose
    /// layer is data.
    pub const LAYER: usize = 4900;
    /// The movie view `UIScene_SetMovieView` stores.
    pub const VIEW: usize = 0x1328;
    pub const KIND_LAYERED: u8 = 2;
    /// The layer the game's own kind-2 overlays use last in its pass order (0, 9, 8, 10); no
    /// kind-2 scene of the game is on layer 0.
    pub const LAYER_OVERLAY: u32 = 10;
    /// Scene vtable slots of its recursive lock.
    pub const VT_LOCK: usize = 8;
    pub const VT_UNLOCK: usize = 16;
}

/// Entity pool object (peds and vehicles share the layout).
pub mod pool {
    pub const STORAGE: usize = 0x00;
    pub const STRIDE: usize = 0x08;
    pub const CAPACITY: usize = 0x0C;
    /// Pointer to `u32 flags[capacity]`; bits 17..26 are the slot generation.
    pub const FLAGS: usize = 0x28;
    /// A slot is live when `(live_mask & !flags[i]) == 0`.
    pub const LIVE_MASK: usize = 0x30;
    /// The generation bits of a slot's flags.
    pub const GENERATION_MASK: u32 = 0x07FE_0000;
}

/// Entity facade (`CEntity`, shared by peds and vehicles).
pub mod entity {
    /// Archetype pointer.
    pub const ARCHETYPE: usize = 0x20;
    /// Matrix rows (float4 each).
    pub const RIGHT: usize = 0x40;
    pub const FORWARD: usize = 0x50;
    pub const UP: usize = 0x60;
    /// Packed position: `f32 xRem, f32 yRem, f32 z, i16 cellX, i16 cellY`; world = rem + CELL * cell.
    pub const POSITION: usize = 0x70;
    pub const POSITION_CELL: f32 = 32.0;
    /// ECS entity id (bits 0..16 slot, 17..21 type).
    pub const ID: usize = 0x9C;
}

/// Model archetypes.
pub mod archetype {
    /// The 64-bit model hash.
    pub const MODEL_HASH: usize = 0x60;
    /// Model type in the low 3 bits.
    pub const MODEL_TYPE: usize = 153;
    pub const MODEL_TYPE_MASK: u8 = 7;
    pub const TYPE_VEHICLE: u8 = 5;
    pub const TYPE_PED: u8 = 6;
    /// Model id meaning "none" (low 22 bits).
    pub const INVALID_MODEL_ID: u32 = 0x3F_FFFF;
}

/// The CPed vtable and the slots called through it (checked by the patcher).
pub const CPED_VTABLE: u32 = 0x062F_7170;
/// `void SetPosition(CEntity*, const float4* worldPos, bool updateWorld, bool updatePhysics, bool warp)`.
pub const VT_SET_POSITION: u32 = 0x178;
pub const CPED_SET_POSITION: u32 = 0x052A_E150;
/// `void SetHeading(CEntity*, float radians)`.
pub const VT_SET_HEADING: u32 = 0x180;
pub const CPED_SET_HEADING: u32 = 0x01A3_A160;

// =================================================================================================
// Models
// =================================================================================================

site!(
    /// `CBaseModelInfo* GetArchetypeFromHashKey(u64 hash, u32* outModelId, bool)`.
    GET_ARCHETYPE_FROM_HASH, 0x000B_F810, [0x56 0x57 0x55 0x53 0x48 0x85 0xc9 0x74 0x4b 0x44 0x8b 0x15 0xb4 0x64 0x61 0x07]);
site!(
    /// `bool HasModelLoaded(u32 modelId)`.
    HAS_MODEL_LOADED, 0x04F1_6110, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x28 0x89 0xcd 0x81 0xe5 0xff 0xff 0x3f 0x00]);

// =================================================================================================
// Vehicles
// =================================================================================================

site!(
    /// `VehicleCreateParams::VehicleCreateParams(params*)`.
    VEH_PARAMS_CTOR, 0x0528_5AB0, [0x56 0x57 0x53 0x48 0x83 0xec 0x30 0xc5 0xf8 0x29 0x74 0x24 0x20 0x31 0xc0]);
site!(
    /// `CVehicle* CreateVehicleFromParams(params*)`: the synchronous creation vehicle population
    /// uses. Checks the model and budget, allocates from the vehicle pool, constructs and sets up;
    /// null if it can't.
    CREATE_VEHICLE_FROM_PARAMS, 0x0236_3CB0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0xe8 0xd3 0xff 0xff 0xff 0x84 0xc0 0x74 0x4c]);
site!(
    /// `bool World_RegisterNewEntity(manager, entity, params*, int slot /* -1 = allocate */)`: what
    /// vehicle population calls right after creation. The manager keeps the params pointer until it
    /// has processed the new entity.
    WORLD_REGISTER_NEW_ENTITY, 0x00A7_E7E0, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x4c 0x89 0xc3 0x48 0x89 0xd7 0x48 0x89 0xce]);
site!(
    /// `mov rcx, [rip+X]`: X ([`WORLD_ENTITY_MANAGER`]) is the world entity manager.
    WORLD_MANAGER_READ, 0x00C2_FA70, [0x48 0x8b 0x0d 0xb9 0xb2 0xd7 0x08]);
pub const WORLD_ENTITY_MANAGER: u32 = 0x099A_AD30;
site!(
    /// `mov eax, [rip+X]` in the script vehicle creator: X ([`VEHICLE_COUNTER`]) is the creation
    /// counter stored into each params block.
    VEHICLE_COUNTER_READ, 0x04AB_8BED, [0x8b 0x05 0x5d 0x2b 0x76 0x05]);
pub const VEHICLE_COUNTER: u32 = 0x0A21_B750;
site!(
    /// Destructor of the params sub-object at [`vehicle_params::SUB_OBJECT`] (a `jmp` thunk).
    VEH_PARAMS_SUB_DTOR, 0x0528_58A0, [0xe9 0x2b 0x00 0x00 0x00 0xcc]);
site!(
    /// Releases the object pointer at [`vehicle_params::RESOURCE`] (null-safe).
    VEH_PARAMS_RELEASE, 0x0522_4170, [0x48 0x85 0xc9 0x0f 0x85 0x07 0x00 0x00 0x00 0xc3]);
site!(
    /// The game heap's free (a `jmp` thunk).
    GAME_FREE, 0x04D9_C130, [0xe9 0x1b 0x00 0x00 0x00 0xcc]);

/// `VehicleCreateParams`, filled the way the game's script vehicle creator fills it.
pub mod vehicle_params {
    pub const SIZE: usize = 0x800;
    /// How long a registered params block is kept before it is cleaned up (ms).
    pub const KEEP_MS: u64 = 3000;
    pub const MODEL_ID: usize = 0x630;
    /// u64: creation kind (5) and source (7).
    pub const KIND: usize = 0x634;
    pub const KIND_VALUE: u64 = 0x0000_0007_0000_0005;
    pub const ENTITY_TYPE: usize = 0x644;
    pub const ENTITY_TYPE_VALUE: u16 = 6;
    /// Four float4 rows: right, forward, up, position (plain world floats).
    pub const MATRIX: usize = 0x650;
    /// u32 creation counter (from [`super::VEHICLE_COUNTER`], pre-incremented).
    pub const COUNTER: usize = 0x2D0;
    /// "Has variation data" flag. Left at its default (1) without the data, vehicle setup
    /// dereferences an empty object, so it is cleared.
    pub const HAS_VARIATION: usize = 0x129;

    /// The rest of the script creator's defaults, applied after the constructor.
    pub const DEFAULTS: &[(usize, Value)] = &[
        (0x730, Value::U16(0x10)),
        (0x691, Value::U8(1)),
        (0x693, Value::U8(0)),
        (0x694, Value::U8(0)),
        (0x696, Value::U8(1)),
        (0x6E0, Value::U8(6)),
        (0x2D8, Value::U32(u32::MAX)),
        (0x2DC, Value::U32(0)),
        (0x098, Value::U32(0)),
        (0x09D, Value::U8(0)),
        (0x6C4, Value::U8(0)),
        (0x6C6, Value::U8(1)),
        (0x120, Value::U32(0)),
        (0x0D8, Value::U32(0)),
        (0x0DC, Value::U32(0)),
        (0x6D6, Value::U8(0)),
        (0x6D8, Value::F32(0.0)),
        (0x6D7, Value::U8(0)),
        (0x695, Value::U8(1)),
        (0x277, Value::U8(1)),
    ];

    /// A typed default value.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Value {
        U8(u8),
        U16(u16),
        U32(u32),
        F32(f32),
    }

    // Cleanup, in the script creator's order.
    pub const SUB_OBJECT: usize = 0x280;
    pub const SUB_OBJECT_TAG: usize = 0xD0;
    pub const SUB_OBJECT_TAG_VALUE: u64 = 0x16;
    pub const BUFFER_A_TAG: usize = 0x158;
    pub const BUFFER_A_TAG_VALUE: u64 = 0x10;
    pub const BUFFER_A_LEN: usize = 0x144;
    pub const BUFFER_A_CAP: usize = 0x140;
    pub const BUFFER_A: usize = 0x148;
    pub const RESOURCE: usize = 0x130;
    pub const BUFFER_B_LEN: usize = 0xCC;
    pub const BUFFER_B: usize = 0xD0;
}

// --- Seating a ped -------------------------------------------------------------------------------

site!(
    /// `PedVehicleComponent* GetOrCreate(CPed*)`, as the game's create-ped-inside-vehicle path
    /// calls it before seating.
    PED_VEHICLE_COMPONENT, 0x01B6_1240, [0x56 0x57 0x48 0x83 0xec 0x48 0x8b 0xb9 0x9c 0x00 0x00 0x00 0x48 0x89 0xce 0x89 0xf9]);
site!(
    /// `void SetPedInVehicle(PedVehicleComponent*, CVehicle*, int seat, int flags, float)`.
    SET_PED_IN_VEHICLE, 0x0162_8870, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0x68 0x03 0x00 0x00]);
/// Seat 0 is the driver.
pub const SEAT_DRIVER: u32 = 0;
/// Flags for an immediate placement (what the create-inside-vehicle path passes).
pub const SET_IN_VEHICLE_WARP: u64 = 0x10;

site!(
    /// `void Ped_SetDamageMultiplier(CPed*, int type, float mult)` (`mult` in xmm2): what the
    /// game's damage-proofs script command runs. Creates the ped's multiplier block (all 1.0) if it
    /// has none, then stores one of the [`damage::TYPES`] values. Every damage event is scaled by
    /// its type's value, and dropped entirely (no health loss, hit reaction or death) below 1e-6.
    PED_SET_DAMAGE_MULTIPLIER, 0x04BE_3640, [0x56 0x48 0x83 0xec 0x30 0xc5 0xf8 0x29 0x74 0x24 0x20 0xc5 0xf8 0x28 0xf2 0x89 0xd6 0xe8 0x5a 0x9f 0xff 0xff 0x48 0x85]);
site!(
    /// `PedComponent32* (u32 entityId)`: +[`damage::MULTIPLIERS`] points at the ped's damage
    /// multiplier block (null until one is set).
    PED_COMPONENT_32, 0x04ED_A820, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1 0xff 0xff 0x01 0x00 0x0f 0xaf 0x0d 0x91]);

/// Per-ped damage multipliers.
pub mod damage {
    /// In ped component 32: the multiplier block pointer.
    pub const MULTIPLIERS: usize = 0x110;
    /// In the block: `f32` for type `t` at `FIRST + STRIDE * t`.
    pub const FIRST: usize = 0xE4;
    pub const STRIDE: usize = 12;
    /// How many damage types there are.
    pub const TYPES: usize = 19;
}

site!(
    /// `u8 GetPedDeathState(u32 entityId)`: [`death_state`] values.
    PED_DEATH_STATE, 0x04E2_3950, [0x81 0xe1 0xff 0xff 0x01 0x00 0x81 0xf9 0xff 0xff 0x01 0x00 0x74 0x0c 0x48 0x8b 0x05 0x73 0xf8 0xe0 0x02 0x0f 0xb6 0x04]);
pub mod death_state {
    pub const ALIVE: u8 = 0;
    pub const DOWNED: u8 = 4;
    /// Dying and dead: a heal doesn't help.
    pub const DYING: u8 = 5;
}
site!(
    /// `void PedDowned_RestoreHealth(CPed*)`: the first half of getting a downed ped up (health to
    /// the revive value, downed bits cleared). Reads the health component unchecked: only on a
    /// downed ped.
    PED_REVIVE_DOWNED, 0x02B8_2940, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x8b 0x99 0x9c 0x00 0x00 0x00 0x48 0x89 0xcf 0x89 0xd9 0xe8 0xe9 0x6c 0x4c 0x02 0x48]);
site!(
    /// `void Ped_SetDowned(CPed*, u32 downed)`; with health above 0, 0 makes the ped alive again.
    PED_SET_DOWNED, 0x01FC_7960, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x48 0x8b 0x99 0x9c 0x00 0x00 0x00 0x48 0x89 0xce 0x89 0xd7 0x89 0xd9 0xe8 0xc5]);
site!(
    /// `void Ped_SetHealth(CPed*, float health (xmm1), u8)`; creates the health component if missing.
    PED_SET_HEALTH, 0x0191_D9B0, [0x56 0x53 0x48 0x83 0xec 0x38 0xc5 0xf8 0x29 0x74 0x24 0x20 0x48 0x89 0xce 0x8b 0x89 0x9c 0x00 0x00 0x00 0x44 0x89 0xc3]);
site!(
    /// `float Ped_GetMaxHealth(CPed*)`.
    PED_GET_MAX_HEALTH, 0x0088_B860, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x8b 0x89 0x9c 0x00 0x00 0x00 0xe8 0x0d 0xc3 0x52 0x04 0x48 0x85 0xc0 0x74 0x0e]);
site!(
    /// `void Inv_SetInfiniteClip(inv + QUERY, bool)`: shots use no ammo, so weapons never reload.
    INV_SET_INFINITE_CLIP, 0x02EE_5150, [0x8a 0x81 0xbe 0x02 0x00 0x00 0x24 0xfe 0x08 0xd0 0x88 0x81 0xbe 0x02 0x00 0x00 0xc3]);
site!(
    /// `void Inv_SetInfiniteAmmo(inv + QUERY, bool)`: reserve ammo of every type never runs out.
    INV_SET_INFINITE_AMMO, 0x01DB_4130, [0x8a 0x81 0xbd 0x02 0x00 0x00 0xf6 0xd2 0xc0 0xe2 0x04 0x80 0xca 0x0f 0x0f 0xb6 0xd2 0xd0 0xc0 0x41 0x89 0xc0 0x41 0x80]);
site!(
    /// `PedComponent15* GetOrCreate(CPed*)`: +[`PED_COMP15_FLAGS`] bit [`PED_COMP15_INFINITE_CLIP`]
    /// is the ped side of the infinite-clip setting.
    PED_COMPONENT_15, 0x052D_A260, [0x56 0x48 0x83 0xec 0x50 0x48 0x89 0xce 0x8b 0x89 0x9c 0x00 0x00 0x00 0xe8 0x3d 0x15 0xc0 0xff 0x48 0x85 0xc0 0x74 0x06]);
pub const PED_COMP15_FLAGS: usize = 0x15D4;
pub const PED_COMP15_INFINITE_CLIP: u32 = 0x800;
site!(
    /// `void Ped_SetConfigFlag(CPed*, u32 flag, bool)`.
    PED_SET_CONFIG_FLAG, 0x0126_7370, [0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x28 0x8b 0xa9 0x9c 0x00 0x00 0x00 0x48 0x89 0xcf 0x44 0x89 0xc3 0x89 0xd6 0x89 0xe9]);
/// Config flag: the ped's stamina doesn't drain.
pub const CONFIG_FLAG_INFINITE_STAMINA: u32 = 540;
site!(
    /// `bool Ped_HasInfiniteStamina(CPed*)` (tests [`CONFIG_FLAG_INFINITE_STAMINA`]).
    PED_INFINITE_STAMINA, 0x0197_1320, [0x48 0x83 0xec 0x28 0x48 0x83 0xe1 0xf0 0x8b 0x89 0x9c 0x00 0x00 0x00 0xe8 0x4d 0x4f 0x58 0x03 0x48 0x85 0xc0 0x74 0x18]);
/// In the player component ([`PED_COMPONENT_51`]): `f32` sprint multiplier, 0..=[`RUN_MULTIPLIER_MAX`].
pub const PLAYER_RUN_MULTIPLIER: usize = 0x1C0;
pub const RUN_MULTIPLIER_MAX: f32 = 2.0;

// --- World: clock, weather, time scale -------------------------------------------------------------------

site!(
    /// `void Clock_SetTime(i32 hour, i32 minute, i32 second)`: sets the game clock (validated), and pins
    /// the clock struct [`GAME_CLOCK`] (`vmovups ymm0, [rip+X]`).
    CLOCK_SET_TIME, 0x01AB_9B20, [0x56 0x57 0x53 0x48 0x83 0xec 0x50 0xc5 0xfc 0x10 0x05 0x91 0x32 0x0a 0x09 0x45 0x89 0xc1 0x41 0x89 0xd0 0x89 0xca 0x48]);
/// The game clock: `u32` hour at +[`CLOCK_HOUR`], minute at +[`CLOCK_MINUTE`].
pub const GAME_CLOCK: u32 = 0x0AB5_CDC0;
pub const CLOCK_HOUR: usize = 0x10;
pub const CLOCK_MINUTE: usize = 0x14;
site!(
    /// `bool Clock_IsPaused()`: `(byte [rip+X] | byte [rip+Y]) & 1`, X = [`CLOCK_PAUSED_BY_SCRIPT`].
    CLOCK_IS_PAUSED, 0x0301_3890, [0x8a 0x05 0x9b 0xc7 0x2c 0x06 0x0a 0x05 0xc4 0x0c 0xff 0x04 0x24 0x01 0xc3]);
/// `u8`: 1 stops the clock (what the pause-clock script command sets; missions may reset it).
pub const CLOCK_PAUSED_BY_SCRIPT: u32 = 0x092E_0031;

site!(
    /// `i32 Weather_GetTypeIndexFromHash(u32 hash)`: -1 if the game has no such weather type.
    WEATHER_INDEX, 0x01CD_5210, [0x8b 0x05 0xbe 0x0c 0xe7 0x08 0x48 0x85 0xc0 0x74 0x1d 0x48 0x8b 0x15 0xb6 0x0c 0xe7 0x08 0x45 0x31 0xc0 0x42 0x39 0x0c]);
site!(
    /// In the same function: `mov edx, [rip+X] ... mov r9, [rip+Y]`, X = [`WEATHER_COUNT`],
    /// Y = [`WEATHER_TYPES`].
    WEATHER_TYPES_READ, 0x01CD_5238, [0x8b 0x15 0x42 0x0c 0xe7 0x08 0xb8 0xff 0xff 0xff 0xff 0x48 0x85 0xd2 0x74 0x1b 0x4c 0x8b 0x0d 0x69 0x0c 0xe7 0x08]);
/// `u32` number of weather types; `*(u64*)WEATHER_TYPES` = entries of [`WEATHER_TYPE_SIZE`] bytes, the
/// type's name hash (joaat) first.
pub const WEATHER_COUNT: u32 = 0x0AB4_5E80;
pub const WEATHER_TYPES: u32 = 0x0AB4_5EB8;
pub const WEATHER_TYPE_SIZE: usize = 56;
site!(
    /// `void Weather_ResetForcedTransition(u8 1)`.
    WEATHER_RESET_FORCED, 0x0237_0E20, [0x31 0xc0 0x89 0x05 0x98 0x53 0x7d 0x08 0xc6 0x05 0x97 0x53 0x7d 0x08 0x00 0x84 0xc9 0x75 0x06 0x8b 0x05 0x8f 0x53 0x7d]);
site!(
    /// `void Weather_SetNowPersist(u32 index, u8 flags)`: this weather, now, until cleared.
    WEATHER_SET_NOW_PERSIST, 0x0237_1E60, [0x56 0x57 0x48 0x83 0xec 0x28 0x39 0x0d 0x14 0x40 0x7d 0x08 0x76 0x4f 0x89 0xd6 0x89 0xcf 0xe8 0xc9 0xea 0xff 0xff 0x89]);
site!(
    /// `void Weather_ClearPersist()`: back to the natural weather cycle; pins [`WEATHER_PERSIST`]
    /// (`mov dword [rip+X], -1`).
    WEATHER_CLEAR_PERSIST, 0x0237_0E70, [0x48 0x83 0xec 0x28 0xc5 0xf0 0x57 0xc9 0xb9 0xff 0xff 0xff 0xff 0x41 0xb0 0x01 0xc7 0x05 0x42 0x53 0x7d 0x08 0xff 0xff]);
/// `i32` index of the persisting weather type, -1 when the weather cycles.
pub const WEATHER_PERSIST: u32 = 0x0AB4_61CC;
/// Weather type names, by their joaat hash.
pub const WEATHER_NAMES: [(u32, &str); 15] = [
    (0x97AA_0A79, "Extra sunny"),
    (0x36A8_3D84, "Clear"),
    (0x30FD_AF5C, "Clouds"),
    (0x10DC_F4B5, "Smog"),
    (0xAE73_7644, "Foggy"),
    (0xBB89_8D2D, "Overcast"),
    (0x54A6_9840, "Rain"),
    (0xB677_829F, "Thunder"),
    (0x6DB1_A50D, "Clearing"),
    (0xA4CA_1326, "Neutral"),
    (0xEFB6_EFF6, "Snow"),
    (0x27EA_2814, "Blizzard"),
    (0x23FB_812B, "Light snow"),
    (0xAAC9_C895, "Christmas"),
    (0xC91A_3202, "Halloween"),
];

site!(
    /// `void TimeWarp_SetScript(float scale (xmm0))`: the script time scale (1.0 normal, less is
    /// slower); ignored while [`TIME_WARP_BLOCKED`] is set (pinned: `cmp byte [rip+X], 0`).
    TIME_SCALE_SET, 0x03E9_57B0, [0x48 0x83 0xec 0x18 0xc5 0xf8 0x29 0x34 0x24 0x80 0x3d 0xb8 0x2a 0xa6 0x05 0x00 0x75 0x7b 0xc5 0xfa 0x11 0x05 0x2a 0x31]);
pub const TIME_WARP_BLOCKED: u32 = 0x098F_8278;

// --- World: waypoint, ground, clearing the area -------------------------------------------------------

site!(
    /// `WaypointMgr* Waypoint_GetMgr()`: `mov rax, [rip+X]; ret`, X = [`WAYPOINT_MGR`].
    WAYPOINT_MGR_READ, 0x00D8_A760, [0x48 0x8b 0x05 0x01 0x1b 0x77 0x06 0xc3]);
pub const WAYPOINT_MGR: u32 = 0x074F_C268;
pub mod waypoint {
    /// Slot 0 (the player's map waypoint): blip pointer (0 = none), "set" flag, world x and y.
    pub const BLIP: usize = 0x08;
    pub const SET_FLAG: usize = 0x2E;
    pub const X: usize = 0x14;
    pub const Y: usize = 0x18;
}
site!(
    /// `bool GetGroundZAndNormal(const float4* pos (16-aligned), float* outZ, float4* outNormal)`: a
    /// downward probe against loaded collision, from `pos`.
    GROUND_Z, 0x019A_FE80, [0x56 0x57 0x48 0x83 0xec 0x38 0xc5 0xf8 0x28 0x01 0xc4 0xe2 0x79 0x18 0x0d 0xb9 0x70 0x61 0x04 0xc4 0xe2 0x79 0x18 0x15]);
site!(
    /// `float HeightMap_GetHeight(float x (xmm0), float y (xmm1))`: the terrain height map, available
    /// where collision isn't loaded (0 until the map is up).
    HEIGHTMAP_HEIGHT, 0x04E7_8810, [0x56 0x57 0x53 0x48 0x81 0xec 0x80 0x00 0x00 0x00 0xc5 0x78 0x29 0x54 0x24 0x70 0xc5 0x78 0x29 0x4c 0x24 0x60 0xc5 0x78]);

site!(
    /// `void Vehicle_DeleteDeferred(CVehicle*, u32 0)`: queues the vehicle for deletion.
    VEHICLE_DELETE, 0x009E_A7E0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x8b 0x89 0x9c 0x00 0x00 0x00 0xe8 0x4d 0xbb 0x3c 0x04 0x48 0x85 0xc0 0x74 0x12]);
site!(
    /// `void Ped_DeleteDeferred(CPed*)`: cleans the ped up and queues it for deletion.
    PED_DELETE, 0x0124_D700, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x48 0x85 0xc9 0x74 0x08 0x48 0x89 0xf1 0xe8 0xbb 0x87 0x25 0x01 0x48 0x85 0xf6]);
site!(
    /// `bool Ped_CanBeDeletedFlags(CPed*, 0, 0, 0, 0, 0, 0)`: with all flags 0, only ambient peds
    /// outside the player's group and not tied to a script.
    PED_CAN_BE_DELETED, 0x004C_8910, [0x48 0x83 0xec 0x28 0xc5 0xf9 0x6e 0xc2 0x44 0x8a 0x5c 0x24 0x50 0x8a 0x44 0x24 0x60 0x44 0x8a 0x54 0x24 0x58 0x48 0x8d]);
site!(
    /// `void* Entity_GetScriptOwner(entity)`: non-null if a script (a mission) owns the entity.
    ENTITY_SCRIPT_OWNER, 0x00B8_2E60, [0x48 0x83 0xec 0x28 0xe8 0x37 0x91 0x2b 0x04 0x8b 0x15 0xcd 0x09 0xf6 0x09 0x48 0x89 0xc1 0xe8 0xb9 0xc5 0x30 0x04 0x48]);
site!(
    /// `bool Vehicle_HasNonRandomOccupant(u32 entityId)`.
    VEHICLE_NONRANDOM_OCCUPANT, 0x002F_AE00, [0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x20 0xe8 0x71 0x89 0xbb 0x04 0x31 0xff 0x48 0x85 0xc0 0x74 0x45 0x48 0x8b]);
/// `u32` at +[`ENTITY_POPULATION`]: bits 18..21 are the population type; 1..=5 are ambient.
pub const ENTITY_POPULATION: usize = 0xE8;

// --- On-screen messages ----------------------------------------------------------------------------------

site!(
    /// `UiMsgQueue* GetUiMessageQueue()`: `mov rax, [rip+X]; ret`, X = [`UI_MSG_QUEUE`].
    UI_MSG_QUEUE_READ, 0x0012_68F0, [0x48 0x8b 0x05 0x31 0x86 0x78 0x07 0xc3]);
pub const UI_MSG_QUEUE: u32 = 0x078A_EF28;
site!(
    /// `void UiMsgQueue_ShowText(queue, const char* utf8)`: a short text message on screen; shown for
    /// a time that follows the text's length. The text is copied.
    UI_SHOW_TEXT, 0x0225_CA60, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0xcf 0x48 0x89 0xd1 0x48 0x89 0xd6 0xe8 0x2c 0xd5 0x81 0x03 0x89 0xc0 0x48 0x89]);

// --- Vehicles: repair, upright, speed, invincibility -------------------------------------------------

site!(
    /// `void SetPedIntoVehicle_Impl(CPed*, CVehicle*, bool anySeat, u32 seat)`: what the game's
    /// put-ped-in-vehicle script command runs: it clears the ped's tasks (which can otherwise keep it
    /// where it is), then seats it at once through [`SET_PED_IN_VEHICLE`].
    PED_INTO_VEHICLE, 0x04C0_3280, [0x41 0x57 0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x38 0x44 0x89 0xcd 0x45 0x89 0xc6 0x48 0x89 0xd6 0x49 0x89 0xcf]);

site!(
    /// `void Vehicle_RequestFix(CVehicle*)`: the game's own full repair (what its heal cheat uses).
    /// The repair systems apply it on the next frame.
    VEHICLE_REQUEST_FIX, 0x01D1_B1C0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x8b 0x89 0x9c 0x00 0x00 0x00 0xe8 0x6d 0xe4 0x32 0x03 0x48 0x85 0xc0 0x74 0x08]);
site!(
    /// `PartHealthComp* (u32 entityId)`: `u32` count at [`VEH_PARTS_COUNT`], 20-byte entries at
    /// `*(+VEH_PARTS)`.
    VEHICLE_PART_HEALTH, 0x0505_72A0, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x04 0x00 0x75 0x3a 0x81 0xe1 0xff 0xff 0x01 0x00 0x0f 0xaf 0x0d 0x29]);
pub const VEH_PARTS_COUNT: usize = 196;
pub const VEH_PARTS: usize = 200;
pub const VEH_PART_SIZE: usize = 20;
site!(
    /// `void PartHealth_RestoreToMax(entry)`.
    VEHICLE_PART_RESTORE, 0x03D2_E580, [0xc5 0xfa 0x10 0x09 0xe9 0xf7 0xc3 0x31 0xfc]);
site!(
    /// `ShaderParams* Entity_GetShaderParams(drawable)`; the drawable is `*(entity + ENTITY_DRAWABLE)`.
    ENTITY_SHADER_PARAMS, 0x04F5_6F90, [0x48 0x83 0xc1 0x18 0xba 0x15 0x00 0x00 0x00 0xe9 0x32 0x96 0x11 0x00]);
pub const ENTITY_DRAWABLE: usize = 0x28;
site!(
    /// `void ShaderParams_SetDirt(params, float dirt (xmm1, 0..1), u8 0)`.
    SHADER_SET_DIRT, 0x0120_8100, [0x45 0x84 0xc0 0x74 0x26 0xc5 0xfa 0x11 0x89 0x7c 0x06 0x00 0x00 0xc5 0xf8 0x28 0xc1 0xc5 0xfa 0x10 0x89 0x78 0x06 0x00]);
site!(
    /// `void CVehicle::SetHeading(CVehicle*, float heading (xmm1))`: rebuilds an upright matrix around
    /// the vehicle's position. Reached through vtable slot [`VT_SET_HEADING`].
    CVEHICLE_SET_HEADING, 0x05CA_E750, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x89 0xce 0xe8 0x12 0xbf 0xd8 0xfb 0x8b 0xbe 0x9c 0x00 0x00 0x00 0x89 0xf9 0xe8 0xa5]);
site!(
    /// `void Vehicle_PlaceOnGroundProperly(CVehicle*)`: settles the vehicle on its wheels on the ground
    /// (what the spawn cheat runs after placing a car).
    VEHICLE_PLACE_ON_GROUND, 0x01CC_8570, [0x56 0x53 0x48 0x81 0xec 0x18 0x01 0x00 0x00 0xc5 0xfa 0x10 0x05 0x57 0xe9 0x2f 0x04 0xc5 0xfb 0x10 0x0d 0x37 0x16 0x49]);
site!(
    /// `PhysicsComp* (u32 entityId)`.
    PHYSICS_COMPONENT, 0x050B_B780, [0xb8 0x11 0x05 0x00 0x00 0x48 0x8d 0x15 0x24 0x3c 0xb0 0x05 0xc4 0xe2 0x78 0xf7 0xc1 0x4c 0x69 0xc0 0x38 0x02 0x00 0x00]);
site!(
    /// `void PhysComp_SetVelocity(comp, const float4* velocity)` (m/s, world axes).
    PHYSICS_SET_VELOCITY, 0x001E_3B80, [0x56 0x57 0x48 0x83 0xec 0x48 0x48 0x8b 0x41 0x08 0x48 0x89 0xce 0x48 0x89 0xd7 0x48 0x83 0xe0 0xf0 0x48 0x8b 0x48 0x38]);
site!(
    /// `HealthComp* (u32 entityId)` (null if the entity has none yet). For vehicles, byte
    /// [`VEH_DAMAGE_PROOF`] bits [`VEH_DAMAGE_PROOF_ALL`] make the game reject all damage.
    HEALTH_COMPONENT, 0x0504_9640, [0xb8 0x11 0x05 0x00 0x00 0x48 0x8d 0x15 0x64 0x5d 0xb7 0x05 0xc4 0xe2 0x78 0xf7 0xc1 0x4c 0x69 0xc0 0x38 0x02 0x00 0x00]);
pub const VEH_DAMAGE_PROOF: usize = 0x2B0;
site!(
    /// `HealthComp* GetOrCreateHealthComponent(world, CEntity*)`, `world` = `*(u64*)ECS_WORLD`: the
    /// health component, created if the entity has none yet (vehicles get one when first damaged).
    HEALTH_COMPONENT_CREATE, 0x01A6_1C00, [0x56 0x57 0x48 0x83 0xec 0x48 0x48 0x89 0xcf 0x8b 0x8a 0x9c 0x00 0x00 0x00 0x48 0x89 0xd6 0xe8 0x29 0x7a 0x5e 0x03 0x48]);
/// The entity-component world the component functions take (a game global; checked for null).
pub const ECS_WORLD: u32 = 0x0AB5_6E30;
pub const VEH_DAMAGE_PROOF_ALL: u8 = 0b111;

site!(
    /// `PedComponent51* (u32 entityId)`: +[`PED_VEHICLE_INFO`] points at the ped's in-vehicle info.
    PED_COMPONENT_51, 0x04DA_6540, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a]);
pub const PED_VEHICLE_INFO: usize = 0x1080;
/// In-vehicle info: flags (bit [`VEHICLE_INFO_IN_VEHICLE`]) and the vehicle's entity id.
pub const VEHICLE_INFO_FLAGS: usize = 180;
pub const VEHICLE_INFO_IN_VEHICLE: u8 = 2;
pub const VEHICLE_INFO_VEHICLE_ID: usize = 248;
site!(
    /// `PedVehicleComponent* (u32 entityId)` without creating it. Set synchronously by
    /// [`SET_PED_IN_VEHICLE`]: flags bit 0x20 = seated, +2200 = that `CVehicle*`.
    PED_COMPONENT_71, 0x04DD_7540, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1]);
pub const PED_VEHCOMP_FLAGS: usize = 16;
pub const PED_VEHCOMP_IN_VEHICLE: u32 = 0x20;
pub const PED_VEHCOMP_VEHICLE: usize = 2200;

// =================================================================================================
// Weapons
// =================================================================================================

site!(
    /// `void EntityToScriptHandle(CEntity*, Handle16* out, int mode)`; natives use mode 2.
    ENTITY_TO_SCRIPT_HANDLE, 0x002A_6520, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x38 0xc5 0xf8 0x57 0xc0 0x48 0x89 0xd6]);
site!(
    /// `Rec* ItemDefRegistry_FindByHash(registry, u32 joaat)`: every item the game defines, loaded
    /// or not. `rec + ITEMDEF_REC_TYPE` is the item type ([`ITEM_TYPE_WEAPON`] for weapons).
    ITEMDEF_FIND, 0x00B1_ED80, [0x56 0x57 0x48 0x83 0xec 0x28 0x89 0xd6 0x48 0x89 0xcf 0xe8 0x80 0xfb 0xe1 0xff]);
site!(
    /// `mov rax, [rip+X]` in `ItemDef_GetPlacementRule`: X ([`ITEMDEF_REGISTRY`]) holds the item
    /// definition registry.
    ITEMDEF_REGISTRY_READ, 0x0333_9ED9, [0x48 0x8b 0x05 0xc0 0xd6 0x87 0x07]);
pub const ITEMDEF_REGISTRY: u32 = 0x0ABB_75A0;
/// The registry's entry array (`*(registry + ITEMDEF_ENTRIES)`, sorted by hash), its `u16` count, and
/// the entry size; the record [`ITEMDEF_FIND`] returns is `entry + ITEMDEF_ENTRY_REC`.
pub const ITEMDEF_ENTRIES: usize = 0x58;
pub const ITEMDEF_COUNT: usize = 0x60;
pub const ITEMDEF_ENTRY_SIZE: usize = 104;
pub const ITEMDEF_ENTRY_REC: usize = 8;
/// Weapon items the game hides from players.
pub const HIDDEN_WEAPONS: [u32; 3] = [0x86C4_F67D, 0x0621_0773, 0x3858_6BE1];
site!(
    /// `bool ItemDef_GetNameLabel(u32 itemHash, u32* outLabel, bool pickupVariant)`: the text label of an
    /// item's display name (for [`TEXT_GET_STRING`]); pass `false` for the name the HUD shows.
    ITEMDEF_NAME_LABEL, 0x0306_1EF0, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x44 0x89 0xc3 0x48 0x89 0xd7 0x89 0xce 0x89 0x0a 0xe8 0x0a 0xca 0x8d 0xfd 0x84 0xc0]);
site!(
    /// `bool Inventory_CanAddWeapon(inv + QUERY, WeaponInfo*, bool 0)`: whether the ped can take the
    /// weapon now (it has an item, fits a slot, isn't owned already).
    INV_CAN_ADD_WEAPON, 0x02EC_72C0, [0x41 0x57 0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x48 0x8b 0x6a 0x20 0x48 0x89 0xce 0x48 0x8b 0x0d 0xc7 0x02 0xcf]);
/// WeaponInfo: `*(info + WEAPON_INFO_DATA) + WEAPON_DATA_GROUP` is the weapon group hash.
pub const WEAPON_INFO_DATA: usize = 0x10;
pub const WEAPON_DATA_GROUP: usize = 0x2C;
/// Weapon groups (joaat of the group name), in the weapon wheel's order.
pub const WEAPON_GROUPS: [(u32, &str); 13] = [
    (0x451B_04BC, "Machine gun"),
    (0x18D5_FA97, "Pistol"),
    (0xDC8F_B3E9, ""),
    (0xBE5B_8969, "Revolver"),
    (0x39D5_C192, "Rifle"),
    (0x3343_1399, "Shotgun"),
    (0xC6E9_A5C5, "SMG"),
    (0xB7BB_D827, "Sniper"),
    (0xD493_21D4, "Melee"),
    (0xDCE4_BB7D, ""),
    (0x5C4C_5883, "Thrown"),
    (0xA27A_4F9F, "Heavy"),
    (0x2926_8262, "Stun gun"),
];

/// In an item-definition record: the item's name hash (u32) and its type hash (u32).
pub const ITEMDEF_REC_HASH: usize = 0x08;
pub const ITEMDEF_REC_TYPE: usize = 0x10;
/// `joaat("weapon")`, the item type of weapons.
pub const ITEM_TYPE_WEAPON: u32 = 0xE68A_4A98;
site!(
    /// `WeaponInfo* WeaponInfo_FindByHash(u32 joaat)`. Only weapons whose info has been loaded are
    /// found, so it doesn't tell whether the game has a weapon; use [`ITEMDEF_FIND`] for that.
    WEAPON_INFO_FIND, 0x0008_1790, [0x41 0x57 0x41 0x56 0x41 0x54 0x56 0x57 0x53 0x48 0x83 0xec 0x28 0x85 0xc9 0x0f]);
site!(
    /// `Inventory* Inventory_Get(u32 entityId)`; null if the ped has none.
    INVENTORY_GET, 0x050A_B0D0, [0x48 0x83 0xec 0x28 0xe8 0x17 0x00 0x00 0x00 0x48 0x85 0xc0 0x74 0x09 0x48 0x8b]);
site!(
    /// `void Inventory_AddWeapon(inv+QUERY, u32* outTxn, WeaponGiveReq*, Callback*)`: how pickups add
    /// a weapon item. Queued; `txn == 0` means refused.
    INV_ADD_WEAPON, 0x02EE_4C60, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0xd8]);
site!(
    /// `Item* Inventory_FindItemByDefHash(inv+QUERY, u32* hash, int* slot, int* mode)`.
    INV_FIND_ITEM_BY_DEF, 0x01AE_EB20, [0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0xd0 0x00 0x00 0x00 0x48 0x89 0xd6]);
site!(
    /// `void Script_EquipPedInventoryWeapon(CPed*, u32 key[4], int, int slot, bool instant, bool force, int mode)`.
    EQUIP_INVENTORY_WEAPON, 0x04AA_3160, [0x41 0x57 0x41 0x56 0x41 0x54 0x56 0x57 0x53 0x48 0x83 0xec 0x48 0x48 0x85 0xc9]);
site!(
    /// `EquipComponent* (u32 entityId)`.
    EQUIP_COMPONENT, 0x050E_1520, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1]);
site!(
    /// `bool Equip_Request(equip+0x10, key16*, u32 hand, EquipReq*)`: asks the player's equip logic
    /// to draw an inventory item into a hand.
    EQUIP_REQUEST, 0x0053_2B80, [0x48 0x83 0xec 0x68 0xc4 0xc1 0x7c 0x10 0x01 0x48 0x8d 0x44 0x24 0x30 0xc5 0xfc]);
site!(
    /// `WeaponManager* (u32 entityId)`; null if none.
    PED_WEAPON_MGR_COMPONENT, 0x04F3_A1D0, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x3a 0x81 0xe1]);
site!(
    /// `u32 EquipSlots_GetWeaponHash(slots*, u32 hand)`: what is in a hand (0 = nothing).
    EQUIP_SLOTS_GET_WEAPON_HASH, 0x00C1_73E0, [0x48 0x83 0xec 0x28 0xe8 0x17 0x00 0x00 0x00 0x48 0x89 0xc1 0x31 0xc0 0x48 0x85]);
site!(
    /// `void Script_SetPedWeaponsEnabled(Handle16*, bool)`: sets [`WEAPON_MGR_ENABLED_BIT`], without
    /// which no weapon object is created for an equip.
    PED_SET_WEAPONS_ENABLED, 0x04AA_44C0, [0x53 0x48 0x83 0xec 0x30 0x48 0x8b 0x01 0x48 0x8b 0x49 0x08 0x48 0x89 0x44 0x24]);

site!(
    /// `Weapon* EquipSlots_GetWeapon(slots*, u32 hand)`: the weapon object in a hand (0 = right,
    /// 1 = left), or null. The object the accuracy code takes ([`AIM_SPREAD_GET`]).
    EQUIP_SLOTS_GET_WEAPON, 0x0547_39B0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0xe8 0xf3 0x3b 0xc2 0xff 0x48 0x85 0xc0 0x75 0x14 0x48 0x8b 0x4e 0x10 0x8b 0x96]);

/// Weapon manager fields.
pub const WEAPON_MGR_EQUIP_SLOTS: usize = 0x1410;
pub const WEAPON_MGR_ENABLED: usize = 0x1454;
pub const WEAPON_MGR_ENABLED_BIT: u8 = 0x20;
/// Byte whose bit 0x10 picks the equip request's mode (1 if set, else 2).
pub const WEAPON_MGR_EQUIP_MODE: usize = 0x49;

/// Inventory fields.
pub mod inventory {
    /// The item-query sub-object the add/find functions take.
    pub const QUERY: usize = 0x190;
    /// Item container pointer; its hash map: u32 group count at +0x60, groups at +0x68 (each 16
    /// control bytes, then 16 × `{u64 key0, u64 key1, Item*}`; control byte >= 0x80 = empty).
    pub const CONTAINER: usize = 0x10;
    pub const MAP_GROUP_COUNT: usize = 0x60;
    pub const MAP_GROUPS: usize = 0x68;
    pub const MAP_GROUP_SIZE: usize = 400;
    /// Item: 16-byte key, definition pointer (`def + DEF_HASH` = u32 weapon joaat).
    pub const ITEM_KEY: usize = 0x20;
    pub const ITEM_DEF: usize = 0x38;
    pub const DEF_HASH: usize = 0x08;
    /// `WeaponGiveReq` (zeroed, then these fields).
    pub const GIVE_REQ_SIZE: usize = 0x88;
    pub const GIVE_WEAPON_HASH: usize = 0x64;
    pub const GIVE_REASON: usize = 0x70;
    pub const GIVE_AMMO: usize = 0x74;
    pub const GIVE_SLOT_HINT: usize = 0x78;
    /// "No slot": the game picks the weapon slot.
    pub const SLOT_NONE: u32 = 0xA121_2100;
    /// The reason pickups pass.
    pub const REASON_PICKUP: u32 = 0xBC93_F7C8;
    pub const CALLBACK_SIZE: usize = 0x70;
    /// `EquipReq` block size for [`super::EQUIP_REQUEST`].
    pub const EQUIP_REQ_SIZE: usize = 0x30;
    /// Equip component: the request target is at +0x10.
    pub const EQUIP_TARGET: usize = 0x10;
}

// =================================================================================================
// Wanted level
// =================================================================================================

site!(
    /// `CWantedComp* GetWantedComponent(u32 entityId)` (ECS component 74); null for peds without one
    /// (only players have one).
    WANTED_COMPONENT, 0x00D0_1E10, [0x89 0xc8 0x25 0x00 0x00 0x3e 0x00 0x3d 0x00 0x00 0x06 0x00 0x75 0x23 0x81 0xe1 0xff 0xff 0x01 0x00 0x0f 0xaf 0x0d 0xa1]);
site!(
    /// `void Script_ClearPlayerWantedLevel(CPed*)`: what the clear-wanted script command runs
    /// (clears the level and the incidents, refreshes the HUD for the local player).
    WANTED_CLEAR_FOR_PLAYER, 0x03EB_8530, [0x56 0x57 0x48 0x83 0xec 0x28 0x48 0x85 0xc9 0x74 0x42 0x8b 0xb9 0x9c 0x00 0x00 0x00 0x48 0x89 0xce 0x89 0xf9 0xe8 0x95]);
site!(
    /// `void Wanted_SetLevelForPed(CPed*, int level, bool, bool, bool)`, called as `(ped, n, 1, 1, 1)`
    /// like the set-wanted script command. Takes effect in the same call. 0 clears thoroughly (also
    /// the ped's group and police tasks on it). Raising does nothing while crimes are ignored; a
    /// level above the maximum raises the maximum.
    WANTED_SET_LEVEL, 0x0236_7480, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0xd8 0x01 0x00 0x00 0x48 0x89 0xce 0x85 0xd2]);
site!(
    /// `void Wanted_SetMaxLevel(int max)`: writes [`WANTED_MAX_LEVEL_GLOBAL`] (its `mov [rip+X], ecx`
    /// is in these bytes) and the matching point cap. 0 = never wanted: every point write clamps to 0.
    WANTED_SET_MAX_LEVEL, 0x0582_F080, [0x56 0x57 0x48 0x83 0xec 0x28 0x89 0x0d 0x40 0x16 0x7f 0x04 0x83 0xf9 0x06 0x7c 0x13 0x8b 0x0d 0x25 0x5c 0x61 0x04 0x89]);
/// `g_WantedMaxLevel` (i32, default [`WANTED_MAX_LEVEL`]).
pub const WANTED_MAX_LEVEL_GLOBAL: u32 = 0x0A02_06CC;
site!(
    /// `Wanted_RecomputeLevel`: pins the points (+0x5F28) and level ([`WANTED_CURRENT_LEVEL`]) offsets.
    WANTED_LEVEL_READ, 0x009B_1440, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x8b 0x89 0x28 0x5f 0x00 0x00 0x89 0xd7 0x8b 0x9e 0x2c 0x5f 0x00 0x00]);
site!(
    /// `Wanted_IgnoresCrimes`: pins [`WANTED_FLAGS`] bit [`WANTED_IGNORE_CRIMES`] (`mov eax, [rcx+0x14];
    /// and eax, 0x20`).
    WANTED_IGNORE_READ, 0x000E_A540, [0x85 0xd2 0x75 0x19 0x8b 0x41 0x14 0x83 0xe0 0x20 0x0b 0x81 0x38 0x5f 0x00 0x00 0x75 0x0f 0x83 0xb9 0x40 0x5f 0x00 0x00]);
/// Current wanted level (i32, 0..=[`WANTED_MAX_LEVEL`]) in the wanted component.
pub const WANTED_CURRENT_LEVEL: usize = 0x5F2C;
/// Wanted flags (u32). With [`WANTED_IGNORE_CRIMES`] set, crimes add no wanted points: police
/// ignore the player's crimes (this is the bit the matching script command sets).
pub const WANTED_FLAGS: usize = 0x14;
pub const WANTED_IGNORE_CRIMES: u32 = 0x20;
/// The game's highest wanted level.
pub const WANTED_MAX_LEVEL: u32 = 6;

// =================================================================================================
// Weapon accuracy (perfect aim)
// =================================================================================================

site!(
    /// `float Weapon_GetAccuracySpread(Weapon*)`: the weapon's spread, the tuning value
    /// `AccuracySpread` (hash 0xC580A49F, at `[[[w+0x28]+0x28]+0x68]+0x24`) or its per-weapon
    /// override (0x145334830). Every use of spread reads it: the HUD reticle (0x145473DC0: size =
    /// (1 - accuracy^2) * spread * scale, accuracy falling as the recoil value at accuracy
    /// object +0x18 builds while firing: the bloom), the fire path's two spread terms
    /// (0x142528830 at 0x14252A3B6, and through 0x140C91940 at 0x14252A548) and the smoothed
    /// spread 0x140C915A0 keeps. Returning 0 pins the reticle at its smallest and fires every shot
    /// down the aim line. Its first 6 bytes (`push rsi; push rdi; sub rsp, 0x78`) are
    /// [`AIM_SPREAD_REDIRECT`]'s.
    AIM_SPREAD_GET, 0x00C9_19F0, [0x56 0x57 0x48 0x83 0xec 0x78 0xc5 0xf8 0x29 0x74 0x24 0x60 0x48 0x89 0xce 0x48 0x8b 0x89 0x48 0x03 0x00 0x00 0xe8 0xa5]);
/// The mod export [`AIM_SPREAD_GET`] is sent to (the trainer's perfect-aim stub).
pub const AIM_SPREAD_EXPORT: &str = "viper_aim_spread_hook";
/// How many bytes of [`AIM_SPREAD_GET`] the redirect replaces; the export continues at `rva + len`.
pub const AIM_SPREAD_LEN: u8 = 6;
pub const AIM_SPREAD_REDIRECT: Redirect = Redirect {
    site: AIM_SPREAD_GET,
    len: AIM_SPREAD_LEN,
    export: AIM_SPREAD_EXPORT,
};
site!(
    /// `float Weapon_GetRecoilRecoveryRate(Weapon*)`: tuning `RecoilRecoveryRate` (hash 0xF2E05687,
    /// accuracy block +0x58) or its override. The recoil value (weapon manager component +0x15A8 =
    /// accuracy object +0x1590 +0x18, 0..1) falls by rate x dt each update (0x140C91700), and the HUD
    /// reticle (0x145473DC0 at 0x1454740DB) predicts the same decay from it. The bloom the reticle
    /// shows is that recoil value, not the spread (seen 2026-11-28: with spread 0 the reticle still
    /// grew). A huge rate empties it at once. Same 6-byte prologue as [`AIM_SPREAD_GET`].
    AIM_RECOVERY_GET, 0x00C9_1820, [0x56 0x57 0x48 0x83 0xec 0x78 0xc5 0xf8 0x29 0x74 0x24 0x60 0x48 0x8b 0x41 0x28 0x48 0x8d 0x7c 0x24 0x48 0x48 0x89 0xce]);
pub const AIM_RECOVERY_EXPORT: &str = "viper_aim_recovery_hook";
pub const AIM_RECOVERY_REDIRECT: Redirect = Redirect {
    site: AIM_RECOVERY_GET,
    len: AIM_SPREAD_LEN,
    export: AIM_RECOVERY_EXPORT,
};
site!(
    /// `float Weapon_GetRecoilAccuracyMin(Weapon*)`: tuning `RecoilAccuracyMin` (hash 0xF8AE8664,
    /// accuracy block +0x4C). The HUD reticle's size is 1 - lerp(Min, Max, recoil)
    /// (0x145473DC0 at 0x145474165..0x1454741AF, sent as its +0xC0), so Min sets each weapon's
    /// resting reticle; the bullet accuracy lerp (0x140C928A0) reads it too. It is an INACCURACY: 0 = perfect.
    AIM_ACCURACY_MIN_GET, 0x00B1_D370, [0x56 0x57 0x48 0x83 0xec 0x78 0xc5 0xf8 0x29 0x74 0x24 0x60 0x48 0x8b 0x41 0x28 0x48 0x8d 0x7c 0x24 0x48 0x48 0x89 0xce]);
pub const AIM_ACCURACY_MIN_EXPORT: &str = "viper_aim_accuracy_min_hook";
pub const AIM_ACCURACY_MIN_REDIRECT: Redirect = Redirect {
    site: AIM_ACCURACY_MIN_GET,
    len: AIM_SPREAD_LEN,
    export: AIM_ACCURACY_MIN_EXPORT,
};
site!(
    /// `float Weapon_GetRecoilAccuracyMax(Weapon*)`: tuning `RecoilAccuracyMax` (hash 0x648541A7,
    /// accuracy block +0x50): the other end of that lerp, reached at full recoil.
    AIM_ACCURACY_MAX_GET, 0x00B1_D720, [0x56 0x57 0x48 0x83 0xec 0x78 0xc5 0xf8 0x29 0x74 0x24 0x60 0x48 0x8b 0x41 0x28 0x48 0x8d 0x7c 0x24 0x48 0x48 0x89 0xce]);
pub const AIM_ACCURACY_MAX_EXPORT: &str = "viper_aim_accuracy_max_hook";
pub const AIM_ACCURACY_MAX_REDIRECT: Redirect = Redirect {
    site: AIM_ACCURACY_MAX_GET,
    len: AIM_SPREAD_LEN,
    export: AIM_ACCURACY_MAX_EXPORT,
};
site!(
    /// `void AimCamControl_Update(ctl*, const float4* input)` (ctl = camera +0x1250): the aim
    /// camera's per-frame turn. Called once a frame from 0x14420A0E0, whose input is
    /// (value + extra) x scale per axis: heading ([ctl+0x48] + [ctl+0x50]) x [ctl+0x4C], pitch
    /// ([ctl+0x1E8] + [ctl+0x1F0]) x [ctl+0x1EC]. The values are last frame's angles; the extras
    /// carry the firing climb (seen 2026-11-29 02:47: stick delta [ctl+0xA70] zero while the
    /// pitch rose 0.02 -> 0.43 rad). The function then adds the stick (0x1408F3960) and stores
    /// the result at [ctl+0x1C40]. First 6 bytes `push r15; push r14; push rsi; push rdi`.
    AIM_CAM_UPDATE, 0x008F_36C0, [0x41 0x57 0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x81 0xec 0x88 0x00 0x00 0x00 0x4c 0x8d 0x7c 0x24 0x60 0xc5 0xf8 0x57 0xc0]);
pub const AIM_CAM_EXPORT: &str = "viper_aim_cam_hook";
pub const AIM_CAM_LEN: u8 = 6;
pub const AIM_CAM_REDIRECT: Redirect = Redirect {
    site: AIM_CAM_UPDATE,
    len: AIM_CAM_LEN,
    export: AIM_CAM_EXPORT,
};
/// In the weapon manager component ([`PED_WEAPON_MGR_COMPONENT`]): `f32` recoil, 0..1 (the bloom).
pub const WEAPON_MGR_RECOIL: usize = 0x15A8;

// =================================================================================================
// The game's vehicle cheat
// =================================================================================================

site!(
    /// `void Cheat_SpawnVehicle(u64 modelHash)`: the effect behind the game's vehicle cheats. Loads
    /// the model synchronously, removes the previous cheat vehicle, needs 5 free vehicle-pool slots,
    /// and queues the vehicle, which appears next to the player shortly after (no handle is
    /// returned, and the player is not seated). Like every cheat effect it first marks the profile
    /// as having used cheats (a stat that may affect achievements).
    CHEAT_SPAWN_VEHICLE, 0x0301_1D30, [0x56 0x48 0x81 0xec 0xe0 0x07 0x00 0x00 0xc5 0xf8 0x29 0xb4 0x24 0xd0 0x07 0x00 0x00 0x48 0x8d 0x74 0x24 0x2c 0x45 0x31]);
/// The vehicle models the game's cheat effects spawn (64-bit model hashes; their names are not
/// known). The first one is used by two cheats.
pub const CHEAT_VEHICLES: [u64; 8] = [
    0x1D27_91CE_E56C_976B,
    0x3B9B_283A_5603_D341,
    0x4E86_41A5_68EE_2D15,
    0x71C4_65A1_4056_5342,
    0xC39F_87F8_ECBD_A3FB,
    0x76E8_A9BA_E0C0_7D92,
    0x53B4_CEE6_BF57_A0AC,
    0x10D3_23D5_55AC_74DB,
];

// =================================================================================================

/// The supported build.
pub const SUPPORTED: Build = Build {
    name: "Xbox Series game_scarlett_master.exe 1.0.2.1",
    timestamp: TIMESTAMP,
    size_of_image: SIZE_OF_IMAGE,
    preferred_base: PREFERRED_BASE,
    input_dispatch: INPUT_DISPATCH,
    sites: &[
        FIND_PLAYER_PED,
        PED_FROM_ID,
        VEHICLE_FROM_ID,
        GET_ARCHETYPE_FROM_HASH,
        HAS_MODEL_LOADED,
        VEH_PARAMS_CTOR,
        CREATE_VEHICLE_FROM_PARAMS,
        WORLD_REGISTER_NEW_ENTITY,
        WORLD_MANAGER_READ,
        VEHICLE_COUNTER_READ,
        VEH_PARAMS_SUB_DTOR,
        VEH_PARAMS_RELEASE,
        GAME_FREE,
        PED_VEHICLE_COMPONENT,
        SET_PED_IN_VEHICLE,
        PED_COMPONENT_51,
        PED_COMPONENT_71,
        PED_SET_DAMAGE_MULTIPLIER,
        PED_COMPONENT_32,
        PED_DEATH_STATE,
        PED_REVIVE_DOWNED,
        PED_SET_DOWNED,
        PED_SET_HEALTH,
        PED_GET_MAX_HEALTH,
        INV_SET_INFINITE_CLIP,
        INV_SET_INFINITE_AMMO,
        PED_COMPONENT_15,
        PED_SET_CONFIG_FLAG,
        PED_INFINITE_STAMINA,
        PED_INTO_VEHICLE,
        VEHICLE_REQUEST_FIX,
        VEHICLE_PART_HEALTH,
        VEHICLE_PART_RESTORE,
        ENTITY_SHADER_PARAMS,
        SHADER_SET_DIRT,
        CVEHICLE_SET_HEADING,
        VEHICLE_PLACE_ON_GROUND,
        PHYSICS_COMPONENT,
        PHYSICS_SET_VELOCITY,
        HEALTH_COMPONENT,
        HEALTH_COMPONENT_CREATE,
        ITEMDEF_NAME_LABEL,
        INV_CAN_ADD_WEAPON,
        UI_MSG_QUEUE_READ,
        UI_SHOW_TEXT,
        CLOCK_SET_TIME,
        CLOCK_IS_PAUSED,
        WEATHER_INDEX,
        WEATHER_TYPES_READ,
        WEATHER_RESET_FORCED,
        WEATHER_SET_NOW_PERSIST,
        WEATHER_CLEAR_PERSIST,
        TIME_SCALE_SET,
        WAYPOINT_MGR_READ,
        GROUND_Z,
        HEIGHTMAP_HEIGHT,
        VEHICLE_DELETE,
        PED_DELETE,
        PED_CAN_BE_DELETED,
        ENTITY_SCRIPT_OWNER,
        VEHICLE_NONRANDOM_OCCUPANT,
        ENTITY_TO_SCRIPT_HANDLE,
        WEAPON_INFO_FIND,
        ITEMDEF_FIND,
        ITEMDEF_REGISTRY_READ,
        INVENTORY_GET,
        INV_ADD_WEAPON,
        INV_FIND_ITEM_BY_DEF,
        EQUIP_INVENTORY_WEAPON,
        EQUIP_COMPONENT,
        EQUIP_REQUEST,
        PED_WEAPON_MGR_COMPONENT,
        EQUIP_SLOTS_GET_WEAPON_HASH,
        PED_SET_WEAPONS_ENABLED,
        EQUIP_SLOTS_GET_WEAPON,
        KEYBOARD_STATE_READ,
        WANTED_COMPONENT,
        WANTED_CLEAR_FOR_PLAYER,
        WANTED_SET_LEVEL,
        WANTED_SET_MAX_LEVEL,
        WANTED_LEVEL_READ,
        WANTED_IGNORE_READ,
        CHEAT_SPAWN_VEHICLE,
        VEHICLE_MODEL_HASH_AT,
        TEXT_GET_STRING,
        GFX_CREATE_MOVIE,
        MEMORY_URL,
        SCALEFORM_STORE_ADD_SLOT,
        SCALEFORM_STORE_ENTRY,
        HASH32_NS,
        GAME_ALLOC,
        SF_MOVIE_VIEW_CTOR,
        UI_SCENE_CTOR,
        UI_SCENE_ADD,
        UI_SCENE_FIND,
        UI_SCENE_SET_VIEW,
        UI_SCENE_DESTROY,
        MOVIE_COMPONENT_CTOR,
        MOVIE_DRAW_REGISTER,
        MOVIE_DRAW_UNREGISTER,
        LOCK_ENTER,
        LOCK_LEAVE,
    ],
    vtable_slots: &[
        VtableSlot {
            name: "CPed::SetPosition",
            vtable: CPED_VTABLE,
            slot: VT_SET_POSITION,
            target: CPED_SET_POSITION,
        },
        VtableSlot {
            name: "CPed::SetHeading",
            vtable: CPED_VTABLE,
            slot: VT_SET_HEADING,
            target: CPED_SET_HEADING,
        },
    ],
    redirects: &[AIM_SPREAD_REDIRECT, AIM_RECOVERY_REDIRECT, AIM_ACCURACY_MIN_REDIRECT, AIM_ACCURACY_MAX_REDIRECT, AIM_CAM_REDIRECT],
};
