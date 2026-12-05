//! Builds the Widevine protobuf types from the descriptor of Go's generated messages
//! (`engine/utils/aacstream/cdm`, written by `descriptor_dump_test.go`), so both engines share one schema.
//! `compile_fds` takes the descriptor set directly: no `protoc` is needed to build.

use prost::Message;

fn main() {
    let path = "proto/wv_proto2.fds";
    println!("cargo:rerun-if-changed={path}");
    let bytes = std::fs::read(path).expect("proto/wv_proto2.fds");
    let mut fds = prost_types::FileDescriptorSet::decode(bytes.as_slice()).expect("a FileDescriptorSet");
    // proto2 `required` fields become `optional`: prost cannot tell an absent required field from a zero one, and Go
    // refuses a message without them. The code that reads these messages checks the few that matter (`wv::required`).
    for f in &mut fds.file {
        for m in &mut f.message_type {
            relax(m);
        }
    }
    prost_build::Config::new()
        .compile_fds(fds)
        .expect("generate the Widevine messages");
}

fn relax(m: &mut prost_types::DescriptorProto) {
    for f in &mut m.field {
        if f.label == Some(prost_types::field_descriptor_proto::Label::Required as i32) {
            f.label = Some(prost_types::field_descriptor_proto::Label::Optional as i32);
        }
    }
    for n in &mut m.nested_type {
        relax(n);
    }
}
