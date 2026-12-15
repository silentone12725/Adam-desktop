// Windows audio outputs through Core Audio (IMMDeviceEnumerator), reached with a small PowerShell script that compiles a COM
// wrapper once (Add-Type). The default output is the one for the eConsole role, the role libvlc (mmdevice.c) and Chromium
// (audio_manager_win.cc) both open their default stream on; eMultimedia and eCommunications are ignored. An output key is its endpoint id.

export const PS_SCRIPT = String.raw`
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
[StructLayout(LayoutKind.Sequential)] public struct PKEY { public Guid fmtid; public uint pid; }
[StructLayout(LayoutKind.Explicit)] public struct PV { [FieldOffset(0)] public ushort vt; [FieldOffset(8)] public IntPtr p; }
[ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCollection { int GetCount(out uint n); int Item(uint i, out IMMDevice d); }
[ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice { int Activate(ref Guid id, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o); int OpenPropertyStore(int access, out IPropertyStore s); int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id); int GetState(out int s); }
[ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPropertyStore { int GetCount(out uint c); int GetAt(uint i, out PKEY k); int GetValue(ref PKEY k, out PV v); int SetValue(ref PKEY k, ref PV v); int Commit(); }
[ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator { int EnumAudioEndpoints(int flow, int mask, out IMMDeviceCollection c); int GetDefaultAudioEndpoint(int flow, int role, out IMMDevice d); int GetDevice([MarshalAs(UnmanagedType.LPWStr)] string id, out IMMDevice d); }
[ComImport, Guid("BCDE0395-E52F-44F2-A9A8-4DE6F8C7B6C2")] class MMDeviceEnumeratorCom { }
public static class Out {
  [DllImport("ole32.dll")] static extern int PropVariantClear(ref PV v);
  static string Prop(IMMDevice d, uint pid) {
    IPropertyStore s; d.OpenPropertyStore(0, out s);
    PKEY k = new PKEY { fmtid = new Guid("a45c254e-df1c-4efd-8020-67d146a850e0"), pid = pid };
    PV v; if (s.GetValue(ref k, out v) != 0) return "";
    string r = v.vt == 31 ? Marshal.PtrToStringUni(v.p) : ""; PropVariantClear(ref v); return r ?? "";
  }
  static string J(string s) { return "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\""; }
  static string One(IMMDevice d, string def) {
    string id; d.GetId(out id);
    return "{\"id\":" + J(id) + ",\"name\":" + J(Prop(d, 14)) + ",\"enumerator\":" + J(Prop(d, 24)) + ",\"isDefault\":" + (id == def ? "true" : "false") + "}";
  }
  static IMMDeviceEnumerator E() { return (IMMDeviceEnumerator)new MMDeviceEnumeratorCom(); }
  public static string DefaultId() { IMMDevice d; if (E().GetDefaultAudioEndpoint(0, 0, out d) != 0) return ""; string id; d.GetId(out id); return id; }
  public static string DefaultJson() { IMMDevice d; if (E().GetDefaultAudioEndpoint(0, 0, out d) != 0) return "null"; string id; d.GetId(out id); return One(d, id); }
  public static string ListJson() {
    string def = DefaultId(); IMMDeviceCollection c; E().EnumAudioEndpoints(0, 1, out c);
    uint n; c.GetCount(out n); List<string> a = new List<string>();
    for (uint i = 0; i < n; i++) { IMMDevice d; c.Item(i, out d); a.Add(One(d, def)); }
    return "[" + string.Join(",", a.ToArray()) + "]";
  }
}
'@
`;

export const LIST_SCRIPT = PS_SCRIPT + "\n[Console]::Out.WriteLine([Out]::ListJson())\n";
// Prints the default output as one JSON line at start and again whenever it changes.
export const WATCH_SCRIPT = PS_SCRIPT + `
$last = $null
while ($true) {
  # No audio stack (a server image, a stopped Windows Audio service): stay quiet and keep trying.
  try {
    $id = [Out]::DefaultId()
    if ($id -ne $last) { $last = $id; [Console]::Out.WriteLine([Out]::DefaultJson()); [Console]::Out.Flush() }
  } catch { }
  Start-Sleep -Milliseconds 1000
}
`;

export const encodePs = script => Buffer.from(script, 'utf16le').toString('base64');

// rows: the JSON the script prints. Returns the same shape the Linux side does.
export function parseWinOutputs(rows) {
    return (Array.isArray(rows) ? rows : [rows]).filter(r => r && r.id).map(r => ({
        key: `win:${r.id}`,
        name: r.name || r.id,
        bluetooth: /^BTH/i.test(r.enumerator || ''),
        wired: !/^BTH/i.test(r.enumerator || ''),
        isDefault: !!r.isDefault,
    }));
}
