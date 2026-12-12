/** The GLSL of the liquid glass, loaded as text by Vite (the shaders are the files in shaders/ and run on the GPU). */
import fragment from "./shaders/glass.frag?raw";
import vertex from "./shaders/glass.vert?raw";

export const VERTEX: string = vertex;
export const FRAGMENT: string = fragment;
