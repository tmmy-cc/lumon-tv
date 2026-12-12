//! The frame of the video layer as a GL texture: `frame` talks to /dev/vframe_dmabuf, `decode` imports the planes and
//! converts them on the GPU, `egl` is the dlopen loader of EGL and GLES2 that both use.

pub mod decode;
pub mod egl;
pub mod frame;
