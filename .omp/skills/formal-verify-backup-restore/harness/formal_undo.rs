//! Undo property for `optimize` followed by `backup restore`, checked against a stand-in
//! NVIDIA driver.
//!
//! `check.sh` copies this file to `src/formal_undo.rs` in a scratch copy of the crate and
//! appends `#[cfg(test)] mod formal_undo;` to that copy's `src/main.rs`. The private
//! functions of main.rs are therefore in scope as `super::`, and everything from them down
//! to the NVAPI function pointers in `src/drivers/drs.rs` is the product's own code. Only
//! the driver behind those pointers is replaced, by the `drs_*` functions below.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, Once};

use game_optimizer::ai::prompts::DriverSettings;
use game_optimizer::backup::SettingsBackup;
use game_optimizer::drivers::drs::{
    string_to_wstring, wstring_to_string, NvAPI_Status, NvDRSProfileHandle, NvDRSSessionHandle,
    NVAPI_END_ENUMERATION, NVAPI_INCOMPATIBLE_STRUCT_VERSION, NVAPI_INVALID_ARGUMENT,
    NVAPI_INVALID_HANDLE, NVAPI_OK, NVDRS_APPLICATION, NVDRS_APPLICATION_VER, NVDRS_PROFILE,
    NVDRS_PROFILE_VER, NVDRS_SETTING, NVDRS_SETTING_TYPE, NVDRS_SETTING_VER,
};
use game_optimizer::drivers::nvidia::NvidiaProfileManager;
use game_optimizer::drivers::settings::{
    nvapi_ids, pstate_values, shader_cache_values, thread_control_values, AnisotropicLevel,
    PowerManagementMode, TextureFilterQuality, VSyncMode,
};
use nvapi_sys::nvid::Api;
use nvapi_sys::status::{
    NVAPI_DATATYPE_MISMATCH, NVAPI_EXECUTABLE_ALREADY_IN_USE, NVAPI_EXECUTABLE_NOT_FOUND,
    NVAPI_PROFILE_NAME_IN_USE, NVAPI_PROFILE_NOT_FOUND, NVAPI_SETTING_NOT_FOUND,
};
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestError, TestRng, TestRunner};

use super::{apply_nvidia_driver_settings, capture_nvidia_backup};

// ---------------------------------------------------------------------------------------
// Stand-in driver: an in-memory NVAPI DRS database behind the real C function signatures.
//
// Assumptions about the real driver (state them in SKILL.md when they change):
// - a profile holds one DWORD per setting ID, and GetSetting returns what SetSetting stored
//   or NVAPI_SETTING_NOT_FOUND when the profile has no value for that ID;
// - SetSetting accepts every setting ID;
// - session changes reach the database only on SaveSettings;
// - FindProfileByName matches the exact name;
// - an executable belongs to at most one profile (NVAPI_EXECUTABLE_ALREADY_IN_USE).
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Profile {
    uid: usize,
    name: String,
    predefined: bool,
    apps: Vec<String>,
    settings: BTreeMap<u32, u32>,
}

type Db = Vec<Profile>;

struct Driver {
    /// What the last `NvAPI_DRS_SaveSettings` committed: the state the user's games see.
    saved: Db,
    sessions: BTreeMap<usize, Db>,
    last_session: usize,
    last_uid: usize,
    phase: &'static str,
    /// Every state-changing driver call, tagged with the phase that made it.
    log: Vec<(&'static str, String)>,
}

static DRIVER: Mutex<Driver> = Mutex::new(Driver {
    saved: Vec::new(),
    sessions: BTreeMap::new(),
    last_session: 0,
    last_uid: 0,
    phase: "setup",
    log: Vec::new(),
});

fn driver() -> MutexGuard<'static, Driver> {
    DRIVER.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn find(db: &mut Db, handle: NvDRSProfileHandle) -> Option<&mut Profile> {
    db.iter_mut().find(|p| p.uid == handle as usize)
}

unsafe fn wide_arg(ptr: *const u16) -> String {
    let mut units = Vec::new();
    let mut i = 0;
    while *ptr.add(i) != 0 {
        units.push(*ptr.add(i));
        i += 1;
    }
    String::from_utf16_lossy(&units)
}

extern "C" fn nvapi_initialize() -> NvAPI_Status {
    NVAPI_OK
}

unsafe extern "C" fn drs_create_session(out: *mut NvDRSSessionHandle) -> NvAPI_Status {
    let mut d = driver();
    d.last_session += 1;
    let id = d.last_session;
    d.sessions.insert(id, Vec::new());
    *out = id as NvDRSSessionHandle;
    NVAPI_OK
}

unsafe extern "C" fn drs_destroy_session(s: NvDRSSessionHandle) -> NvAPI_Status {
    driver().sessions.remove(&(s as usize));
    NVAPI_OK
}

unsafe extern "C" fn drs_load_settings(s: NvDRSSessionHandle) -> NvAPI_Status {
    let mut d = driver();
    let saved = d.saved.clone();
    match d.sessions.get_mut(&(s as usize)) {
        Some(db) => {
            *db = saved;
            NVAPI_OK
        }
        None => NVAPI_INVALID_HANDLE,
    }
}

unsafe extern "C" fn drs_save_settings(s: NvDRSSessionHandle) -> NvAPI_Status {
    let mut d = driver();
    match d.sessions.get(&(s as usize)).cloned() {
        Some(db) => {
            d.saved = db;
            NVAPI_OK
        }
        None => NVAPI_INVALID_HANDLE,
    }
}

unsafe extern "C" fn drs_get_num_profiles(s: NvDRSSessionHandle, count: *mut u32) -> NvAPI_Status {
    match driver().sessions.get(&(s as usize)) {
        Some(db) => {
            *count = db.len() as u32;
            NVAPI_OK
        }
        None => NVAPI_INVALID_HANDLE,
    }
}

unsafe extern "C" fn drs_enum_profiles(
    s: NvDRSSessionHandle,
    index: u32,
    out: *mut NvDRSProfileHandle,
) -> NvAPI_Status {
    let d = driver();
    let Some(db) = d.sessions.get(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    match db.get(index as usize) {
        Some(p) => {
            *out = p.uid as NvDRSProfileHandle;
            NVAPI_OK
        }
        None => NVAPI_END_ENUMERATION,
    }
}

unsafe extern "C" fn drs_get_profile_info(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    info: *mut NVDRS_PROFILE,
) -> NvAPI_Status {
    if (*info).version != NVDRS_PROFILE_VER {
        return NVAPI_INCOMPATIBLE_STRUCT_VERSION;
    }
    let mut d = driver();
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    (*info).profile_name = string_to_wstring(&profile.name);
    (*info).is_predefined = profile.predefined as u32;
    (*info).num_of_apps = profile.apps.len() as u32;
    (*info).num_of_settings = profile.settings.len() as u32;
    NVAPI_OK
}

unsafe extern "C" fn drs_enum_applications(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    start: u32,
    count: *mut u32,
    apps: *mut NVDRS_APPLICATION,
) -> NvAPI_Status {
    let mut d = driver();
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    let available = profile.apps.len().saturating_sub(start as usize);
    let n = available.min(*count as usize);
    for i in 0..n {
        let app = &mut *apps.add(i);
        if app.version != NVDRS_APPLICATION_VER {
            return NVAPI_INCOMPATIBLE_STRUCT_VERSION;
        }
        app.app_name = string_to_wstring(&profile.apps[start as usize + i]);
    }
    *count = n as u32;
    if n == 0 {
        NVAPI_END_ENUMERATION
    } else {
        NVAPI_OK
    }
}

unsafe extern "C" fn drs_get_base_profile(
    s: NvDRSSessionHandle,
    out: *mut NvDRSProfileHandle,
) -> NvAPI_Status {
    let d = driver();
    let Some(db) = d.sessions.get(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    match db.iter().find(|p| p.name == BASE_PROFILE) {
        Some(p) => {
            *out = p.uid as NvDRSProfileHandle;
            NVAPI_OK
        }
        None => NVAPI_PROFILE_NOT_FOUND,
    }
}

unsafe extern "C" fn drs_find_profile_by_name(
    s: NvDRSSessionHandle,
    name: *const u16,
    out: *mut NvDRSProfileHandle,
) -> NvAPI_Status {
    let name = wide_arg(name);
    let d = driver();
    let Some(db) = d.sessions.get(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    match db.iter().find(|p| p.name == name) {
        Some(p) => {
            *out = p.uid as NvDRSProfileHandle;
            NVAPI_OK
        }
        None => NVAPI_PROFILE_NOT_FOUND,
    }
}

unsafe extern "C" fn drs_get_setting(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    id: u32,
    setting: *mut NVDRS_SETTING,
) -> NvAPI_Status {
    if (*setting).version != NVDRS_SETTING_VER {
        return NVAPI_INCOMPATIBLE_STRUCT_VERSION;
    }
    let mut d = driver();
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    match profile.settings.get(&id) {
        Some(&value) => {
            (*setting).setting_id = id;
            (*setting).setting_type = NVDRS_SETTING_TYPE::NVDRS_DWORD_TYPE as u32;
            (*setting).current_value.u32_value = value;
            NVAPI_OK
        }
        None => NVAPI_SETTING_NOT_FOUND,
    }
}

unsafe extern "C" fn drs_set_setting(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    setting: *const NVDRS_SETTING,
) -> NvAPI_Status {
    let setting = &*setting;
    if setting.version != NVDRS_SETTING_VER {
        return NVAPI_INCOMPATIBLE_STRUCT_VERSION;
    }
    if setting.setting_type != NVDRS_SETTING_TYPE::NVDRS_DWORD_TYPE as u32 {
        return NVAPI_DATATYPE_MISMATCH;
    }
    let (id, value) = (setting.setting_id, setting.current_value.u32_value);
    let mut guard = driver();
    let d = &mut *guard;
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    profile.settings.insert(id, value);
    d.log.push((
        d.phase,
        format!("SetSetting on profile {:?}: {} = 0x{:08X}", profile.name, id_name(id), value),
    ));
    NVAPI_OK
}

unsafe extern "C" fn drs_create_profile(
    s: NvDRSSessionHandle,
    info: *mut NVDRS_PROFILE,
    out: *mut NvDRSProfileHandle,
) -> NvAPI_Status {
    if (*info).version != NVDRS_PROFILE_VER {
        return NVAPI_INCOMPATIBLE_STRUCT_VERSION;
    }
    let name = wstring_to_string(&(*info).profile_name);
    if name.is_empty() {
        return NVAPI_INVALID_ARGUMENT;
    }
    let mut guard = driver();
    let d = &mut *guard;
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    if db.iter().any(|p| p.name == name) {
        return NVAPI_PROFILE_NAME_IN_USE;
    }
    d.last_uid += 1;
    db.push(Profile {
        uid: d.last_uid,
        name: name.clone(),
        predefined: false,
        apps: Vec::new(),
        settings: BTreeMap::new(),
    });
    *out = d.last_uid as NvDRSProfileHandle;
    d.log.push((d.phase, format!("CreateProfile {:?}", name)));
    NVAPI_OK
}

unsafe extern "C" fn drs_create_application(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    app: *mut NVDRS_APPLICATION,
) -> NvAPI_Status {
    if (*app).version != NVDRS_APPLICATION_VER {
        return NVAPI_INCOMPATIBLE_STRUCT_VERSION;
    }
    let name = wstring_to_string(&(*app).app_name);
    if name.is_empty() {
        return NVAPI_INVALID_ARGUMENT;
    }
    let mut guard = driver();
    let d = &mut *guard;
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let taken = db.iter().any(|x| x.apps.iter().any(|a| a.eq_ignore_ascii_case(&name)));
    if taken {
        return NVAPI_EXECUTABLE_ALREADY_IN_USE;
    }
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    profile.apps.push(name.clone());
    d.log.push((
        d.phase,
        format!("CreateApplication on profile {:?}: attach {:?}", profile.name, name),
    ));
    NVAPI_OK
}

unsafe extern "C" fn drs_delete_profile(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
) -> NvAPI_Status {
    let mut guard = driver();
    let d = &mut *guard;
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(index) = db.iter().position(|x| x.uid == p as usize) else {
        return NVAPI_PROFILE_NOT_FOUND;
    };
    if db[index].predefined {
        return NVAPI_INVALID_ARGUMENT;
    }
    let removed = db.remove(index);
    d.log.push((d.phase, format!("DeleteProfile {:?}", removed.name)));
    NVAPI_OK
}

unsafe extern "C" fn drs_delete_application(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    app_name: *const u16,
) -> NvAPI_Status {
    let name = wide_arg(app_name);
    let mut guard = driver();
    let d = &mut *guard;
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    let Some(index) = profile.apps.iter().position(|a| a.eq_ignore_ascii_case(&name)) else {
        return NVAPI_EXECUTABLE_NOT_FOUND;
    };
    profile.apps.remove(index);
    d.log.push((
        d.phase,
        format!("DeleteApplication on profile {:?}: detach {:?}", profile.name, name),
    ));
    NVAPI_OK
}

unsafe extern "C" fn drs_delete_profile_setting(
    s: NvDRSSessionHandle,
    p: NvDRSProfileHandle,
    id: u32,
) -> NvAPI_Status {
    let mut guard = driver();
    let d = &mut *guard;
    let Some(db) = d.sessions.get_mut(&(s as usize)) else { return NVAPI_INVALID_HANDLE };
    let Some(profile) = find(db, p) else { return NVAPI_PROFILE_NOT_FOUND };
    if profile.settings.remove(&id).is_none() {
        return NVAPI_SETTING_NOT_FOUND;
    }
    d.log.push((
        d.phase,
        format!("DeleteProfileSetting on profile {:?}: {}", profile.name, id_name(id)),
    ));
    NVAPI_OK
}

/// What `nvapi_QueryInterface` resolves in the verification build. Every NVAPI function the
/// product loads in `DrsApi::load` (src/drivers/drs.rs) plus `NvAPI_Initialize`.
extern "C" fn query_interface(id: u32) -> *const c_void {
    macro_rules! table {
        ($($api:ident => $function:ident),* $(,)?) => {
            $( if id == Api::$api.id() { return $function as usize as *const c_void; } )*
        };
    }
    table! {
        NvAPI_Initialize => nvapi_initialize,
        NvAPI_DRS_CreateSession => drs_create_session,
        NvAPI_DRS_DestroySession => drs_destroy_session,
        NvAPI_DRS_LoadSettings => drs_load_settings,
        NvAPI_DRS_SaveSettings => drs_save_settings,
        NvAPI_DRS_GetNumProfiles => drs_get_num_profiles,
        NvAPI_DRS_EnumProfiles => drs_enum_profiles,
        NvAPI_DRS_GetProfileInfo => drs_get_profile_info,
        NvAPI_DRS_EnumApplications => drs_enum_applications,
        NvAPI_DRS_GetBaseProfile => drs_get_base_profile,
        NvAPI_DRS_FindProfileByName => drs_find_profile_by_name,
        NvAPI_DRS_GetSetting => drs_get_setting,
        NvAPI_DRS_SetSetting => drs_set_setting,
        NvAPI_DRS_CreateProfile => drs_create_profile,
        NvAPI_DRS_CreateApplication => drs_create_application,
        NvAPI_DRS_DeleteProfile => drs_delete_profile,
        NvAPI_DRS_DeleteApplication => drs_delete_application,
        NvAPI_DRS_DeleteProfileSetting => drs_delete_profile_setting,
    }
    std::ptr::null()
}

fn install_driver() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| unsafe { nvapi_sys::nvapi::set_query_interface(query_interface) });
}

// ---------------------------------------------------------------------------------------
// The input space.
// ---------------------------------------------------------------------------------------

/// The `game` argument of `optimize`. Quick mode sets `response.game` to the same string.
const GAME: &str = "Elden Ring";
const BASE_PROFILE: &str = "Base Profile";
const UNRELATED_PROFILE: &str = "Unrelated Game";
const BY_EXE_PROFILE: &str = "Publisher Preset";

/// Setting IDs `optimize` can write: every ID `driver_profile_writes` (src/drivers/nvidia.rs)
/// emits for a field that `driver_settings_to_profile` (src/main.rs) can fill.
const OPTIMIZE_IDS: [u32; 11] = [
    nvapi_ids::FRL_FPS,
    nvapi_ids::PRERENDERLIMIT,
    nvapi_ids::VSYNCMODE,
    nvapi_ids::VSYNC_TEAR_CONTROL,
    nvapi_ids::PREFERRED_PSTATE,
    nvapi_ids::SHADER_DISK_CACHE,
    nvapi_ids::OGL_THREAD_CONTROL,
    nvapi_ids::ANISO_MODE_SELECTOR,
    nvapi_ids::ANISO_MODE_LEVEL,
    nvapi_ids::QUALITY_ENHANCEMENTS,
    nvapi_ids::CUDA_FORCE_P2_STATE,
];

/// Setting IDs `optimize` never writes. They stand for the rest of the user's profile.
const BYSTANDER_IDS: [u32; 4] = [
    nvapi_ids::MAXWELL_B_SAMPLE_INTERLEAVE,
    nvapi_ids::LODBIASADJUST,
    nvapi_ids::AA_MODE_SELECTOR,
    nvapi_ids::OGL_IMPLICIT_GPU_AFFINITY,
];

fn tracked_ids() -> Vec<u32> {
    OPTIMIZE_IDS.iter().chain(BYSTANDER_IDS.iter()).copied().collect()
}

fn id_name(id: u32) -> String {
    let name = match id {
        nvapi_ids::FRL_FPS => "FRL_FPS",
        nvapi_ids::PRERENDERLIMIT => "PRERENDERLIMIT",
        nvapi_ids::VSYNCMODE => "VSYNCMODE",
        nvapi_ids::VSYNC_TEAR_CONTROL => "VSYNC_TEAR_CONTROL",
        nvapi_ids::PREFERRED_PSTATE => "PREFERRED_PSTATE",
        nvapi_ids::SHADER_DISK_CACHE => "SHADER_DISK_CACHE",
        nvapi_ids::OGL_THREAD_CONTROL => "OGL_THREAD_CONTROL",
        nvapi_ids::ANISO_MODE_SELECTOR => "ANISO_MODE_SELECTOR",
        nvapi_ids::ANISO_MODE_LEVEL => "ANISO_MODE_LEVEL",
        nvapi_ids::QUALITY_ENHANCEMENTS => "QUALITY_ENHANCEMENTS",
        nvapi_ids::CUDA_FORCE_P2_STATE => "CUDA_FORCE_P2_STATE",
        nvapi_ids::MAXWELL_B_SAMPLE_INTERLEAVE => "MAXWELL_B_SAMPLE_INTERLEAVE",
        nvapi_ids::LODBIASADJUST => "LODBIASADJUST",
        nvapi_ids::AA_MODE_SELECTOR => "AA_MODE_SELECTOR",
        nvapi_ids::OGL_IMPLICIT_GPU_AFFINITY => "OGL_IMPLICIT_GPU_AFFINITY",
        other => return format!("0x{:08X}", other),
    };
    name.to_string()
}

/// The DWORDs the tool itself can write for a setting, taken from the product's encoders.
/// `None` means any DWORD: the tool passes the number through unchanged.
fn tool_values(id: u32) -> Option<Vec<u32>> {
    let vsync = [
        VSyncMode::ApplicationControlled,
        VSyncMode::Off,
        VSyncMode::On,
        VSyncMode::Adaptive,
        VSyncMode::Fast,
    ];
    let aniso = [
        AnisotropicLevel::ApplicationControlled,
        AnisotropicLevel::X2,
        AnisotropicLevel::X4,
        AnisotropicLevel::X8,
        AnisotropicLevel::X16,
    ];
    let mut values: Vec<u32> = match id {
        nvapi_ids::VSYNCMODE => vsync.iter().map(|m| m.to_nvapi_value()).collect(),
        nvapi_ids::VSYNC_TEAR_CONTROL => {
            vsync.iter().filter_map(|m| m.tear_control_value()).collect()
        }
        nvapi_ids::PREFERRED_PSTATE => [
            PowerManagementMode::Adaptive,
            PowerManagementMode::PreferMaxPerformance,
            PowerManagementMode::Optimal,
        ]
        .iter()
        .map(|m| m.to_nvapi_value())
        .collect(),
        nvapi_ids::SHADER_DISK_CACHE => vec![shader_cache_values::OFF, shader_cache_values::ON],
        nvapi_ids::OGL_THREAD_CONTROL => {
            vec![thread_control_values::ENABLE, thread_control_values::DISABLE]
        }
        nvapi_ids::ANISO_MODE_SELECTOR => aniso.iter().map(|l| l.to_selector_value()).collect(),
        nvapi_ids::ANISO_MODE_LEVEL => aniso.iter().map(|l| l.to_nvapi_value()).collect(),
        nvapi_ids::QUALITY_ENHANCEMENTS => [
            TextureFilterQuality::HighQuality,
            TextureFilterQuality::Quality,
            TextureFilterQuality::Performance,
            TextureFilterQuality::HighPerformance,
        ]
        .iter()
        .map(|q| q.to_nvapi_value())
        .collect(),
        nvapi_ids::CUDA_FORCE_P2_STATE => vec![0, 1],
        _ => return None,
    };
    values.sort_unstable();
    values.dedup();
    Some(values)
}

/// Driver values the product names in src/drivers/settings.rs but never writes.
fn named_other_values(id: u32) -> Vec<u32> {
    match id {
        nvapi_ids::PREFERRED_PSTATE => vec![
            pstate_values::OPTIMAL_POWER,
            pstate_values::PREFER_CONSISTENT_PERFORMANCE,
            pstate_values::PREFER_MIN,
        ],
        nvapi_ids::OGL_THREAD_CONTROL => vec![thread_control_values::DEFAULT],
        _ => Vec::new(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// The setting held a DWORD the tool itself can write.
    ToolValue,
    /// The setting held any other DWORD (set in NVIDIA Control Panel or another tool).
    OtherValue,
    /// The profile had no value for the setting.
    NotSet,
}

impl Class {
    fn label(self) -> &'static str {
        match self {
            Class::ToolValue => "tool-value",
            Class::OtherValue => "other-value",
            Class::NotSet => "not-set",
        }
    }
}

fn tool_value(id: u32) -> BoxedStrategy<u32> {
    match tool_values(id) {
        Some(values) => select(values).boxed(),
        None => any::<u32>().boxed(),
    }
}

fn other_value(id: u32) -> BoxedStrategy<u32> {
    let tool = tool_values(id).expect("pass-through settings have no other-value class");
    let random = any::<u32>().prop_filter("a DWORD the tool cannot write", move |v| !tool.contains(v));
    let named = named_other_values(id);
    if named.is_empty() {
        random.boxed()
    } else {
        prop_oneof![select(named), random].boxed()
    }
}

fn prior_in_class(id: u32, class: Class) -> BoxedStrategy<Option<u32>> {
    match class {
        Class::ToolValue => tool_value(id).prop_map(Some).boxed(),
        Class::OtherValue => other_value(id).prop_map(Some).boxed(),
        Class::NotSet => Just(None).boxed(),
    }
}

fn any_prior(id: u32) -> BoxedStrategy<Option<u32>> {
    prop_oneof![Just(None), tool_value(id).prop_map(Some), any::<u32>().prop_map(Some)].boxed()
}

fn word(vocabulary: &'static [&'static str]) -> BoxedStrategy<Option<String>> {
    proptest::option::of(select(vocabulary).prop_map(str::to_string)).boxed()
}

/// A recommendation as `optimize` receives it: every string `driver_settings_to_profile`
/// and `capture_nvidia_backup` (src/main.rs) know, plus one they do not, plus free numbers.
fn recommendation() -> BoxedStrategy<DriverSettings> {
    (
        proptest::option::of(any::<u32>()),
        proptest::option::of(prop_oneof![0u32..=3, any::<u32>()]),
        word(&[
            "off",
            "on",
            "adaptive",
            "fast",
            "app",
            "application",
            "application-controlled",
            "ON",
            "unrecognised",
        ]),
        word(&[
            "adaptive",
            "prefer_max_performance",
            "max-performance",
            "max",
            "optimal",
            "optimal_power",
            "unrecognised",
        ]),
        word(&["high_quality", "quality", "performance", "high_performance", "hq", "unrecognised"]),
        proptest::option::of(prop_oneof![select(vec![0u32, 2, 4, 8, 16]), any::<u32>()]),
        word(&["on", "off", "auto", "true", "false", "enabled", "disabled", "unrecognised"]),
        word(&["on", "off", "unlimited", "disabled", "0", "false"]),
        proptest::option::of(any::<bool>()),
        word(&["on", "off"]),
    )
        .prop_map(
            |(
                frame_rate_limit,
                low_latency_mode,
                vsync,
                power_management,
                texture_filtering,
                anisotropic_filtering,
                threaded_optimization,
                shader_cache,
                cuda_force_p2,
                image_sharpening,
            )| DriverSettings {
                frame_rate_limit,
                low_latency_mode,
                vsync,
                power_management,
                texture_filtering,
                anisotropic_filtering,
                threaded_optimization,
                shader_cache,
                cuda_force_p2,
                image_sharpening,
            },
        )
        .boxed()
}

/// How the game's driver profile exists before `optimize` runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    /// A profile named like the game.
    Named,
    /// A profile under another name with `<game>.exe` attached.
    ByExe,
    /// No profile for the game.
    Absent,
}

#[derive(Clone, Debug)]
struct Case {
    scenario: Scenario,
    exe_attached: bool,
    name_attached: bool,
    game_settings: BTreeMap<u32, u32>,
    unrelated_settings: BTreeMap<u32, u32>,
    recommendation: DriverSettings,
}

fn settings_map(target: Option<(u32, Class)>) -> BoxedStrategy<BTreeMap<u32, u32>> {
    let ids = tracked_ids();
    let values: Vec<BoxedStrategy<Option<u32>>> = ids
        .iter()
        .map(|&id| match target {
            Some((target_id, class)) if target_id == id => prior_in_class(id, class),
            _ => any_prior(id),
        })
        .collect();
    values
        .prop_map(move |values| {
            ids.iter().zip(values).filter_map(|(&id, value)| value.map(|v| (id, v))).collect()
        })
        .boxed()
}

fn case_strategy(scenario: BoxedStrategy<Scenario>, target: Option<(u32, Class)>) -> BoxedStrategy<Case> {
    (scenario, any::<bool>(), any::<bool>(), settings_map(target), settings_map(None), recommendation())
        .prop_map(
            |(scenario, exe_attached, name_attached, game_settings, unrelated_settings, recommendation)| Case {
                scenario,
                exe_attached,
                name_attached,
                game_settings,
                unrelated_settings,
                recommendation,
            },
        )
        .boxed()
}

fn game_exe() -> String {
    format!("{}.exe", GAME)
}

impl Case {
    fn prior_db(&self) -> Db {
        let mut db = vec![
            Profile {
                uid: 1,
                name: BASE_PROFILE.to_string(),
                predefined: true,
                apps: Vec::new(),
                settings: BTreeMap::new(),
            },
            Profile {
                uid: 2,
                name: UNRELATED_PROFILE.to_string(),
                predefined: false,
                apps: vec!["unrelated.exe".to_string()],
                settings: self.unrelated_settings.clone(),
            },
        ];
        match self.scenario {
            Scenario::Named => {
                let mut apps = Vec::new();
                if self.exe_attached {
                    apps.push(game_exe());
                }
                if self.name_attached {
                    apps.push(GAME.to_string());
                }
                db.push(Profile {
                    uid: 3,
                    name: GAME.to_string(),
                    predefined: false,
                    apps,
                    settings: self.game_settings.clone(),
                });
            }
            Scenario::ByExe => db.push(Profile {
                uid: 3,
                name: BY_EXE_PROFILE.to_string(),
                predefined: false,
                apps: vec![game_exe()],
                settings: self.game_settings.clone(),
            }),
            Scenario::Absent => {}
        }
        db
    }
}

// ---------------------------------------------------------------------------------------
// The sequence under test.
// ---------------------------------------------------------------------------------------

struct Run {
    before: Db,
    after: Db,
    backup: serde_json::Value,
    log: Vec<(&'static str, String)>,
}

/// Mirrors the two call sites this check cannot call directly (they need a GPU and stdin):
/// - `optimize` in src/main.rs, from "Create backup" through "Apply NVIDIA driver settings";
/// - the `BackupAction::Restore` arm of `handle_backup` in src/main.rs.
/// The backup file is replaced by the same serde_json round trip `BackupManager::create_backup`
/// and `BackupManager::get_backup` (src/backup.rs) perform.
fn optimize_then_restore(case: &Case) -> Run {
    install_driver();
    let before = case.prior_db();
    {
        let mut d = driver();
        d.saved = before.clone();
        d.sessions.clear();
        d.last_uid = before.iter().map(|p| p.uid).max().unwrap_or(0);
        d.log.clear();
        d.phase = "optimize";
    }

    let nvidia_backup = capture_nvidia_backup(GAME, GAME);
    let backup = SettingsBackup {
        id: "undo-check".to_string(),
        created_at: chrono::Utc::now(),
        game_name: GAME.to_string(),
        executable: Some(format!("{}.exe", GAME)),
        nvidia_settings: nvidia_backup,
        rtss_settings: None,
        lossless_scaling_settings: None,
    };
    let stored = serde_json::to_string_pretty(&backup).expect("backup serializes");
    let _ = apply_nvidia_driver_settings(GAME, GAME, &case.recommendation);

    driver().phase = "restore";
    let backup: SettingsBackup = serde_json::from_str(&stored).expect("backup parses");
    if let Some(nv) = &backup.nvidia_settings {
        let exe = backup
            .executable
            .clone()
            .unwrap_or_else(|| format!("{}.exe", backup.game_name));
        let _ = apply_nvidia_driver_settings(&nv.profile_name, &exe, &nv.settings);
    }

    let d = driver();
    Run {
        before,
        after: d.saved.clone(),
        backup: serde_json::to_value(&backup.nvidia_settings).expect("backup serializes"),
        log: d.log.clone(),
    }
}

// ---------------------------------------------------------------------------------------
// Reading a run.
// ---------------------------------------------------------------------------------------

fn profile<'a>(db: &'a Db, name: &str) -> Option<&'a Profile> {
    db.iter().find(|p| p.name == name)
}

fn show(value: Option<&u32>) -> String {
    match value {
        Some(v) => format!("0x{:08X}", v),
        None => "not set".to_string(),
    }
}

fn without_nulls(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), without_nulls(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A counterexample as a short sequence of steps in the code's words.
fn story(case: &Case, run: &Run, before: String, after: String, mentions: &[&str]) -> String {
    let recommendation = serde_json::to_value(&case.recommendation).expect("serializes");
    let mut lines = vec![
        format!("before    {}", before),
        format!("recommend {}   (the DriverSettings optimize applies)", without_nulls(&recommendation)),
        format!("backup    {}   (the NvidiaBackup optimize stores)", without_nulls(&run.backup)),
    ];
    for phase in ["optimize", "restore"] {
        let calls: Vec<&String> = run
            .log
            .iter()
            .filter(|(p, text)| *p == phase && mentions.iter().any(|m| text.contains(m)))
            .map(|(_, text)| text)
            .collect();
        if calls.is_empty() {
            lines.push(format!("{:<9} makes no such driver call", phase));
        }
        for call in calls {
            lines.push(format!("{:<9} {}", phase, call));
        }
    }
    lines.push(format!("after     {}", after));
    lines.join("\n")
}

fn check_setting(case: &Case, id: u32) -> Result<(), String> {
    let run = optimize_then_restore(case);
    let before = profile(&run.before, GAME).and_then(|p| p.settings.get(&id));
    let after = profile(&run.after, GAME).and_then(|p| p.settings.get(&id));
    if before == after {
        return Ok(());
    }
    let name = id_name(id);
    Err(story(
        case,
        &run,
        format!("profile {:?}: {} = {}", GAME, name, show(before)),
        format!("profile {:?}: {} = {}, expected {}", GAME, name, show(after), show(before)),
        &[&format!(": {} =", name), &format!(": {}", name)],
    ))
}

fn check_bystanders(case: &Case) -> Result<(), String> {
    let run = optimize_then_restore(case);
    for id in BYSTANDER_IDS {
        let before = profile(&run.before, GAME).and_then(|p| p.settings.get(&id));
        let after = profile(&run.after, GAME).and_then(|p| p.settings.get(&id));
        if before != after {
            let name = id_name(id);
            return Err(story(
                case,
                &run,
                format!("profile {:?}: {} = {}", GAME, name, show(before)),
                format!("profile {:?}: {} = {}, expected {}", GAME, name, show(after), show(before)),
                &[&format!(": {}", name), "DeleteProfile"],
            ));
        }
    }
    Ok(())
}

fn profile_names(db: &Db) -> BTreeSet<String> {
    db.iter().map(|p| p.name.clone()).collect()
}

fn check_no_profile_left_behind(case: &Case) -> Result<(), String> {
    let run = optimize_then_restore(case);
    let (before, after) = (profile_names(&run.before), profile_names(&run.after));
    if before == after {
        return Ok(());
    }
    Err(story(
        case,
        &run,
        format!("driver profiles {:?}", before),
        format!("driver profiles {:?}, expected {:?}", after, before),
        &["CreateProfile", "DeleteProfile", "CreateApplication", "SetSetting"],
    ))
}

fn attached(db: &Db, name: &str) -> BTreeSet<String> {
    profile(db, name).map(|p| p.apps.iter().map(|a| a.to_lowercase()).collect()).unwrap_or_default()
}

fn check_attached_executables(case: &Case) -> Result<(), String> {
    let run = optimize_then_restore(case);
    let (before, after) = (attached(&run.before, GAME), attached(&run.after, GAME));
    if before == after {
        return Ok(());
    }
    Err(story(
        case,
        &run,
        format!("profile {:?} has executables {:?}", GAME, before),
        format!("profile {:?} has executables {:?}, expected {:?}", GAME, after, before),
        &["CreateApplication", "DeleteApplication"],
    ))
}

fn check_other_profiles(case: &Case) -> Result<(), String> {
    let run = optimize_then_restore(case);
    for name in [BASE_PROFILE, UNRELATED_PROFILE] {
        if profile(&run.before, name) != profile(&run.after, name) {
            return Err(story(
                case,
                &run,
                format!("{:?}", profile(&run.before, name)),
                format!("{:?}, expected it unchanged", profile(&run.after, name)),
                &[&format!("profile {:?}", name), &format!("DeleteProfile {:?}", name)],
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Cells: the one property, split by where the game's profile started and what is observed,
// so that each cause of a violation shows up under its own name.
// ---------------------------------------------------------------------------------------

struct Outcome {
    cell: String,
    violation: Option<String>,
}

fn run_cell(
    cell: String,
    strategy: BoxedStrategy<Case>,
    check: impl Fn(&Case) -> Result<(), String>,
    cases: u32,
) -> Outcome {
    let config = Config { cases, failure_persistence: None, ..Config::default() };
    let mut runner =
        TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let violation = match runner.run(&strategy, |case| check(&case).map_err(TestCaseError::fail)) {
        Ok(()) => None,
        Err(TestError::Fail(reason, _)) => Some(reason.to_string()),
        Err(TestError::Abort(reason)) => panic!("HARNESS ERROR: cell {} aborted: {}", cell, reason),
    };
    Outcome { cell, violation }
}

/// Fails loudly when the product code cannot reach the stand-in driver, so a broken harness
/// cannot report every cell as holding. It asserts nothing about what the product writes:
/// that is the cells' job.
fn self_check() {
    let manager = NvidiaProfileManager::new()
        .expect("HARNESS ERROR: nvapi::initialize did not reach the stand-in driver");
    assert!(
        manager.session().is_some(),
        "HARNESS ERROR: DrsSession::new found no driver; DrsApi::load asks for an NVAPI \
         function that query_interface in formal_undo.rs does not list"
    );
    drop(manager);

    let canary = Case {
        scenario: Scenario::Named,
        exe_attached: true,
        name_attached: true,
        game_settings: BTreeMap::new(),
        unrelated_settings: BTreeMap::new(),
        recommendation: DriverSettings::default(),
    };
    let before = driver().last_session;
    optimize_then_restore(&canary);
    assert!(
        driver().last_session > before,
        "HARNESS ERROR: optimize_then_restore opened no DRS session on the stand-in driver"
    );
}

#[test]
fn undo_property_cells() {
    install_driver();
    self_check();

    // Fixed on purpose: an adjustable count could be set to zero and report every cell as holding.
    let cases: u32 = 512;
    let named = || Just(Scenario::Named).boxed();
    let mut outcomes = Vec::new();

    for id in OPTIMIZE_IDS {
        for class in [Class::ToolValue, Class::OtherValue, Class::NotSet] {
            if class == Class::OtherValue && tool_values(id).is_none() {
                continue; // every DWORD is a tool value for a pass-through setting
            }
            outcomes.push(run_cell(
                format!("setting/{}/{}", id_name(id), class.label()),
                case_strategy(named(), Some((id, class))),
                move |case| check_setting(case, id),
                cases,
            ));
        }
    }
    outcomes.push(run_cell(
        "setting/bystanders/untouched".to_string(),
        case_strategy(named(), None),
        check_bystanders,
        cases,
    ));
    outcomes.push(run_cell(
        "apps/named/attached-executables-unchanged".to_string(),
        case_strategy(named(), None),
        check_attached_executables,
        cases,
    ));
    outcomes.push(run_cell(
        "profile/by-exe/no-profile-left-behind".to_string(),
        case_strategy(Just(Scenario::ByExe).boxed(), None),
        check_no_profile_left_behind,
        cases,
    ));
    outcomes.push(run_cell(
        "profile/absent/no-profile-left-behind".to_string(),
        case_strategy(Just(Scenario::Absent).boxed(), None),
        check_no_profile_left_behind,
        cases,
    ));
    outcomes.push(run_cell(
        "profile/others/untouched".to_string(),
        case_strategy(select(vec![Scenario::Named, Scenario::ByExe, Scenario::Absent]).boxed(), None),
        check_other_profiles,
        cases,
    ));

    let mut table = String::new();
    let mut counterexamples = String::new();
    for outcome in &outcomes {
        let verdict = if outcome.violation.is_some() { "VIOLATED" } else { "HOLDS" };
        table.push_str(&format!("{}\t{}\t{}\n", outcome.cell, verdict, cases));
        if let Some(text) = &outcome.violation {
            counterexamples.push_str(&format!(
                "== {} ==\nsmallest counterexample found:\n{}\n\n",
                outcome.cell, text
            ));
        }
    }
    print!("{}", table);
    if let Ok(dir) = std::env::var("FORMAL_UNDO_OUT") {
        std::fs::write(format!("{}/cells.tsv", dir), &table).expect("write cells.tsv");
        std::fs::write(format!("{}/counterexamples.txt", dir), &counterexamples)
            .expect("write counterexamples.txt");
    }
}
