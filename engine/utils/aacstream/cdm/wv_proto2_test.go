package wv

import (
	"reflect"
	"strings"
	"testing"

	"google.golang.org/protobuf/proto"
	"google.golang.org/protobuf/reflect/protoreflect"
)

// protoMessages is every message type of wv_proto2.proto, nested ones included.
func protoMessages(t *testing.T) []protoreflect.MessageDescriptor {
	t.Helper()
	var out []protoreflect.MessageDescriptor
	var walk func(protoreflect.MessageDescriptors)
	walk = func(ms protoreflect.MessageDescriptors) {
		for i := 0; i < ms.Len(); i++ {
			out = append(out, ms.Get(i))
			walk(ms.Get(i).Messages())
		}
	}
	walk(File_wv_proto2_proto.Messages())
	return out
}

func scalarValue(f protoreflect.FieldDescriptor) protoreflect.Value {
	switch f.Kind() {
	case protoreflect.BoolKind:
		return protoreflect.ValueOfBool(true)
	case protoreflect.EnumKind:
		v := f.Enum().Values()
		return protoreflect.ValueOfEnum(v.Get(v.Len() - 1).Number())
	case protoreflect.Int32Kind, protoreflect.Sint32Kind, protoreflect.Sfixed32Kind:
		return protoreflect.ValueOfInt32(-7)
	case protoreflect.Int64Kind, protoreflect.Sint64Kind, protoreflect.Sfixed64Kind:
		return protoreflect.ValueOfInt64(-1 << 40)
	case protoreflect.Uint32Kind, protoreflect.Fixed32Kind:
		return protoreflect.ValueOfUint32(1 << 31)
	case protoreflect.Uint64Kind, protoreflect.Fixed64Kind:
		return protoreflect.ValueOfUint64(1 << 40)
	case protoreflect.FloatKind:
		return protoreflect.ValueOfFloat32(1.5)
	case protoreflect.DoubleKind:
		return protoreflect.ValueOfFloat64(2.5)
	case protoreflect.StringKind:
		return protoreflect.ValueOfString("v-" + string(f.Name()))
	case protoreflect.BytesKind:
		return protoreflect.ValueOfBytes([]byte(f.Name()))
	}
	panic("unhandled kind " + f.Kind().String())
}

// fill sets every field of m to a non-default value.
func fill(m protoreflect.Message, depth int) {
	fields := m.Descriptor().Fields()
	for i := 0; i < fields.Len(); i++ {
		f := fields.Get(i)
		isMsg := f.Kind() == protoreflect.MessageKind || f.Kind() == protoreflect.GroupKind
		if isMsg && depth > 3 {
			continue
		}
		switch {
		case f.IsList():
			list := m.Mutable(f).List()
			if isMsg {
				el := list.NewElement()
				fill(el.Message(), depth+1)
				list.Append(el)
			} else {
				list.Append(scalarValue(f))
			}
		case isMsg:
			fill(m.Mutable(f).Message(), depth+1)
		default:
			m.Set(f, scalarValue(f))
		}
	}
}

// goGetter finds the generated struct field and getter for a proto field.
func goGetter(msg proto.Message, f protoreflect.FieldDescriptor) (field, got reflect.Value, ok bool) {
	rv := reflect.ValueOf(msg)
	st := rv.Elem().Type()
	for i := 0; i < st.NumField(); i++ {
		tag := st.Field(i).Tag.Get("protobuf")
		if tag == "" || !strings.Contains(tag+",", ",name="+string(f.Name())+",") {
			continue
		}
		g := rv.MethodByName("Get" + st.Field(i).Name)
		if !g.IsValid() {
			return field, got, false
		}
		return rv.Elem().Field(i), g.Call(nil)[0], true
	}
	return field, got, false
}

// Every message of the licence protocol survives a wire round trip with all fields set, and each generated
// getter returns the field it names; on a nil or empty message it returns the proto default instead of panicking.
func TestProtoMessagesRoundTripAndGetters(t *testing.T) {
	msgs := protoMessages(t)
	if len(msgs) < 40 {
		t.Fatalf("only %d messages found", len(msgs))
	}
	seen := 0
	for _, md := range msgs {
		full := newGoMessage(t, md)
		fill(full.ProtoReflect(), 0)

		wire, err := proto.MarshalOptions{AllowPartial: true}.Marshal(full)
		if err != nil {
			t.Fatalf("%s: marshal: %v", md.Name(), err)
		}
		back := newGoMessage(t, md)
		if err := (proto.UnmarshalOptions{AllowPartial: true}).Unmarshal(wire, back); err != nil {
			t.Fatalf("%s: unmarshal: %v", md.Name(), err)
		}
		if !proto.Equal(full, back) {
			t.Errorf("%s: round trip changed the message", md.Name())
		}

		empty := newGoMessage(t, md)
		nilMsg := reflect.Zero(reflect.TypeOf(empty)).Interface().(proto.Message)
		fields := md.Fields()
		for i := 0; i < fields.Len(); i++ {
			f := fields.Get(i)
			field, got, ok := goGetter(back, f)
			if !ok {
				t.Errorf("%s.%s: no getter", md.Name(), f.Name())
				continue
			}
			seen++
			want := field
			if field.Kind() == reflect.Ptr && field.Type().Elem().Kind() != reflect.Struct {
				want = field.Elem()
			}
			if want.IsValid() && !reflect.DeepEqual(got.Interface(), want.Interface()) {
				t.Errorf("%s.%s: getter = %v, field = %v", md.Name(), f.Name(), got, want)
			}
			for _, m := range []proto.Message{empty, nilMsg} {
				_, def, _ := defaultGetter(m, field.Type(), f)
				checkDefault(t, md, f, def)
			}
		}

		if full.(interface{ String() string }).String() == "" && fields.Len() > 0 {
			t.Errorf("%s: String() is empty for a filled message", md.Name())
		}
		full.(interface{ ProtoMessage() }).ProtoMessage()
		full.(interface{ Reset() }).Reset()
		if !proto.Equal(full, empty) {
			t.Errorf("%s: Reset left fields set", md.Name())
		}
		if raw, idx := full.(interface{ Descriptor() ([]byte, []int) }).Descriptor(); len(raw) == 0 || len(idx) == 0 {
			t.Errorf("%s: no legacy descriptor", md.Name())
		}
	}
	if seen < 150 {
		t.Fatalf("only %d getters checked", seen)
	}
}

func defaultGetter(m proto.Message, _ reflect.Type, f protoreflect.FieldDescriptor) (reflect.Value, reflect.Value, bool) {
	rv := reflect.ValueOf(m)
	st := rv.Type().Elem()
	for i := 0; i < st.NumField(); i++ {
		if strings.Contains(st.Field(i).Tag.Get("protobuf")+",", ",name="+string(f.Name())+",") {
			return reflect.Value{}, rv.MethodByName("Get" + st.Field(i).Name).Call(nil)[0], true
		}
	}
	return reflect.Value{}, reflect.Value{}, false
}

func checkDefault(t *testing.T, md protoreflect.MessageDescriptor, f protoreflect.FieldDescriptor, got reflect.Value) {
	t.Helper()
	switch {
	case f.IsList() || f.Kind() == protoreflect.MessageKind:
		if !got.IsNil() {
			t.Errorf("%s.%s: unset getter = %v, want nil", md.Name(), f.Name(), got)
		}
	case f.Kind() == protoreflect.BytesKind:
		if string(got.Bytes()) != string(f.Default().Bytes()) {
			t.Errorf("%s.%s: unset getter = %q, want the default", md.Name(), f.Name(), got.Bytes())
		}
	case f.Kind() == protoreflect.EnumKind:
		if got.Int() != int64(f.Default().Enum()) {
			t.Errorf("%s.%s: unset getter = %v, want %v", md.Name(), f.Name(), got.Int(), f.Default().Enum())
		}
	default:
		if !reflect.DeepEqual(got.Interface(), f.Default().Interface()) {
			t.Errorf("%s.%s: unset getter = %v, want %v", md.Name(), f.Name(), got, f.Default())
		}
	}
}

func newGoMessage(t *testing.T, md protoreflect.MessageDescriptor) proto.Message {
	t.Helper()
	for i := range file_wv_proto2_proto_msgTypes {
		mi := &file_wv_proto2_proto_msgTypes[i]
		if mi.Descriptor().FullName() == md.FullName() {
			return mi.New().Interface()
		}
	}
	t.Fatalf("no Go type for %s", md.FullName())
	return nil
}

type protoEnum interface {
	protoreflect.Enum
	String() string
	EnumDescriptor() ([]byte, []int)
}

// Each enum prints its proto name, converts back from that name through the legacy JSON form, and rejects an
// unknown name.
func TestProtoEnums(t *testing.T) {
	all := []protoEnum{
		LicenseType(0), ProtocolVersion(0), ClientIdentification_TokenType(0),
		ClientIdentification_ClientCapabilities_HdcpVersion(0), DeviceCertificate_CertificateType(0),
		DeviceCertificateStatus_CertificateStatus(0), License_KeyContainer_KeyType(0),
		License_KeyContainer_SecurityLevel(0), License_KeyContainer_OutputProtection_CGMS(0),
		LicenseError_Error(0), LicenseRequest_RequestType(0), LicenseRequestRaw_RequestType(0),
		ProvisionedDeviceInfo_WvSecurityLevel(0), SignedMessage_MessageType(0), WidevineCencHeader_Algorithm(0),
		SignedLicenseRequest_MessageType(0), SignedLicenseRequestRaw_MessageType(0), SignedLicense_MessageType(0),
		SignedServiceCertificate_MessageType(0),
	}
	for _, zero := range all {
		values := zero.Descriptor().Values()
		typ := reflect.TypeOf(zero)
		for i := 0; i < values.Len(); i++ {
			v := values.Get(i)
			e := reflect.New(typ).Elem()
			e.SetInt(int64(v.Number()))
			x := e.Interface().(protoEnum)
			if x.String() != string(v.Name()) || x.Number() != v.Number() {
				t.Errorf("%v: String %q Number %d, want %s %d", typ, x.String(), x.Number(), v.Name(), v.Number())
			}
			if x.Type().Descriptor().FullName() != zero.Descriptor().FullName() {
				t.Errorf("%v: Type() describes another enum", typ)
			}
			p := e.MethodByName("Enum").Call(nil)[0]
			if p.Elem().Int() != int64(v.Number()) {
				t.Errorf("%v: Enum() = %v", typ, p.Elem())
			}
			parsed := reflect.New(typ)
			u := parsed.MethodByName("UnmarshalJSON")
			if !u.IsValid() {
				continue
			}
			if err := u.Call([]reflect.Value{reflect.ValueOf([]byte(`"` + string(v.Name()) + `"`))})[0]; !err.IsNil() {
				t.Errorf("%v: UnmarshalJSON(%s): %v", typ, v.Name(), err.Interface())
			} else if parsed.Elem().Int() != int64(v.Number()) {
				t.Errorf("%v: UnmarshalJSON(%s) = %d", typ, v.Name(), parsed.Elem().Int())
			}
		}
		if u := reflect.New(typ).MethodByName("UnmarshalJSON"); u.IsValid() {
			if err := u.Call([]reflect.Value{reflect.ValueOf([]byte(`"NO_SUCH_VALUE"`))})[0]; err.IsNil() {
				t.Errorf("%v: an unknown name was accepted", typ)
			}
		}
		if raw, idx := zero.EnumDescriptor(); len(raw) == 0 || len(idx) == 0 {
			t.Errorf("%v: no legacy descriptor", typ)
		}
	}
}
