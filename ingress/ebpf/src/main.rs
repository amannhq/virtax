#![no_std]
#![no_main]
#![expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "aya's program macros hand the kernel's context pointer to a safe function"
)]

mod back;
mod decision;
mod edge;
mod flow;
mod maps;
mod route;
mod wrap;

use aya_ebpf::bindings::TC_ACT_SHOT;
use aya_ebpf::macros::classifier;
use aya_ebpf::programs::TcContext;

#[classifier]
pub fn at_the_edge(ctx: TcContext) -> i32 {
    match maps::config() {
        Some(config) => edge::at_the_edge(&ctx, config),
        None => TC_ACT_SHOT,
    }
}

#[classifier]
pub fn back_out(ctx: TcContext) -> i32 {
    match maps::config() {
        Some(config) => back::back_out(&ctx, config),
        None => TC_ACT_SHOT,
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 4] = *b"GPL\0";
