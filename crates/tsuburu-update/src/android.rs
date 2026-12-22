//! Handing a downloaded APK to the system installer.
//!
//! A phone has no equivalent of writing over the file that is running: an app
//! is replaced by the package installer, which only the operating system may
//! run and which only starts for an intent. So the update ends here rather
//! than in `swap` - the bytes are fetched the same way, and then the installer
//! takes over and asks the reader to confirm.
//!
//! The intent plumbing itself lives in `tsuburu-host`, which the share sheet
//! needs as much as this does.

use std::path::Path;

use jni::JNIEnv;
use jni::objects::{JObject, JString, JValue};
use tsuburu_host::android::{
    GRANT_READ, NEW_TASK, add_flags, application, attached, intent, package_name, start, text, uri,
    uri_for_file,
};

const PACKAGE: &str = "application/vnd.android.package-archive";

/// `PackageManager.MATCH_DEFAULT_ONLY | PackageManager.MATCH_SYSTEM_ONLY`:
/// only what `startActivity` would accept, and only from the system image.
const SYSTEM_DEFAULT_ONLY: i32 = 0x0001_0000 | 0x0010_0000;

/// Opens the installer on `apk`.
///
/// Says whether the installer was opened. A reader who has not allowed this
/// app to install applications gets no installer and no refusal either, so
/// the caller has to be told the difference rather than left to assume the
/// screen came up.
pub fn install(apk: &Path) -> Result<bool, String> {
    attached(|env| ask(env, apk))
}

/// Whether the reader has allowed this app to install applications.
///
/// Worth asking before fetching eighty megabytes, which do not help.
pub fn allowed() -> Result<bool, String> {
    attached(|env| {
        let context = application(env)?;
        may_install(env, &context)
    })
}

/// Opens the one settings screen that can grant it, since an app cannot ask
/// for this permission in a dialogue the way it asks for the camera.
pub fn ask_to_allow() -> Result<(), String> {
    attached(|env| {
        let context = application(env)?;
        let intent = intent(env, "android.settings.MANAGE_UNKNOWN_APP_SOURCES")?;
        let name = package_name(env, &context)?;
        let uri = uri(env, &format!("package:{name}"))?;
        env.call_method(
            &intent,
            "setData",
            "(Landroid/net/Uri;)Landroid/content/Intent;",
            &[JValue::Object(&uri)],
        )
        .map_err(|e| e.to_string())?;
        add_flags(env, &intent, NEW_TASK)?;
        start(env, &context, &intent)
    })
}

fn ask(env: &mut JNIEnv, apk: &Path) -> Result<bool, String> {
    let context = application(env)?;
    if !may_install(env, &context)? {
        return Ok(false);
    }

    let uri = uri_for_file(env, &context, apk)?;
    let intent = intent(env, "android.intent.action.VIEW")?;
    let kind = text(env, PACKAGE)?;
    env.call_method(
        &intent,
        "setDataAndType",
        "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&uri), JValue::Object(&kind)],
    )
    .map_err(|e| e.to_string())?;
    // Addressed to the system installer by name. Left implicit, any app that
    // claims the package type could be picked, and the read grant would hand
    // it the package. Only an empty handler list falls back to the implicit
    // intent, so a phone that reports no system handler still receives
    // updates; a failed JNI lookup fails the update instead. The grant covers
    // only this one package either way.
    if let Some(installer) = system_installer(env, &context, &intent)? {
        let installer = text(env, &installer)?;
        env.call_method(
            &intent,
            "setPackage",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&installer)],
        )
        .map_err(|e| e.to_string())?;
    }
    add_flags(env, &intent, GRANT_READ | NEW_TASK)?;

    start(env, &context, &intent)?;
    Ok(true)
}

/// The package of the installer that came with the phone, if the phone
/// reports one.
///
/// Its name differs between vendors (`com.android.packageinstaller`,
/// `com.google.android.packageinstaller`, ...), so it is asked for rather
/// than written down. Seeing it at all on Android 11 and later takes the
/// `<queries>` entry in the manifest.
fn system_installer(
    env: &mut JNIEnv,
    context: &JObject,
    intent: &JObject,
) -> Result<Option<String>, String> {
    let packages = package_manager(env, context)?;
    let found = env
        .call_method(
            &packages,
            "queryIntentActivities",
            "(Landroid/content/Intent;I)Ljava/util/List;",
            &[JValue::Object(intent), JValue::Int(SYSTEM_DEFAULT_ONLY)],
        )
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())?;
    let count = env
        .call_method(&found, "size", "()I", &[])
        .and_then(|value| value.i())
        .map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for index in 0..count {
        names.push(handler_package(env, &found, index)?);
    }
    Ok(crate::system_installer_among(&names).map(str::to_owned))
}

/// The package name of the `index`th `ResolveInfo` in `found`.
///
/// Each local reference is released on return, so a long handler list does
/// not pile them up in the caller's frame.
fn handler_package(env: &mut JNIEnv, found: &JObject, index: i32) -> Result<String, String> {
    let resolved = env
        .call_method(found, "get", "(I)Ljava/lang/Object;", &[JValue::Int(index)])
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())?;
    let resolved = env.auto_local(resolved);
    let activity = env
        .get_field(&*resolved, "activityInfo", "Landroid/content/pm/ActivityInfo;")
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())?;
    let activity = env.auto_local(activity);
    let name = env
        .get_field(&*activity, "packageName", "Ljava/lang/String;")
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())?;
    let name = env.auto_local(JString::from(name));
    env.get_string(&name).map(Into::into).map_err(|e| e.to_string())
}

fn package_manager<'a>(env: &mut JNIEnv<'a>, context: &JObject) -> Result<JObject<'a>, String> {
    env.call_method(context, "getPackageManager", "()Landroid/content/pm/PackageManager;", &[])
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())
}

fn may_install(env: &mut JNIEnv, context: &JObject) -> Result<bool, String> {
    let packages = package_manager(env, context)?;
    // Only Android 8 and later asks; below it the permission alone is enough
    // and the method is not there to be called.
    match env.call_method(&packages, "canRequestPackageInstalls", "()Z", &[]) {
        Ok(value) => value.z().map_err(|e| e.to_string()),
        Err(_) => {
            env.exception_clear().ok();
            Ok(true)
        }
    }
}
