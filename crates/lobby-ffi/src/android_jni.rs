//! Initializes `ndk_context` on Android so `cpal`'s AAudio host can query `AudioManager`.

use std::{ffi::c_void, ptr, sync::OnceLock};

use jni::sys::{JNIEnv, JavaVM, jobject};

static INITIALIZED: OnceLock<()> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_frisksitron_lobby_mobile_LobbyNativeBridge_initAndroidContext(
    env: *mut JNIEnv,
    _class: jobject,
    context: jobject,
) {
    if env.is_null() || context.is_null() {
        return;
    }
    INITIALIZED.get_or_init(|| {
        // SAFETY: `env` and `context` are valid JNI pointers for the duration of this call; we
        // promote `context` to a process-lived global ref before handing it to `ndk_context`.
        unsafe {
            let functions = *env;
            if functions.is_null() {
                return;
            }
            let mut vm: *mut JavaVM = ptr::null_mut();
            let get_vm = (*functions).v1_1.GetJavaVM;
            if get_vm(env, &mut vm) != 0 || vm.is_null() {
                return;
            }
            let new_global = (*functions).v1_1.NewGlobalRef;
            let global_ctx = new_global(env, context);
            if global_ctx.is_null() {
                return;
            }
            ndk_context::initialize_android_context(
                vm.cast::<c_void>(),
                global_ctx.cast::<c_void>(),
            );
        }
    });
}
