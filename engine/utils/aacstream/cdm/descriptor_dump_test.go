package wv

// ADAM_COMPAT_WRITE=<dir> go test ./utils/aacstream/cdm -run TestDumpWidevineDescriptor writes <dir>/widevine/wv_proto2.fds, the
// serialized FileDescriptorSet of the Go-generated messages. The Rust crate builds its protobuf types from that file with
// prost-build (no protoc needed), so both engines read and write exactly the same schema.

import (
	"os"
	"path/filepath"
	"testing"

	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protodesc"
	"google.golang.org/protobuf/types/descriptorpb"
)

func TestDumpWidevineDescriptor(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to write the descriptor")
	}
	fds := &descriptorpb.FileDescriptorSet{File: []*descriptorpb.FileDescriptorProto{protodesc.ToFileDescriptorProto(File_wv_proto2_proto)}}
	b, err := proto.MarshalOptions{Deterministic: true}.Marshal(fds)
	if err != nil {
		t.Fatal(err)
	}
	p := filepath.Join(dir, "widevine")
	if err := os.MkdirAll(p, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(p, "wv_proto2.fds"), b, 0o644); err != nil {
		t.Fatal(err)
	}
}
