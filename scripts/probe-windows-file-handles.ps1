# Synthetic probe only; never use for agent files. The absolute fixture path is
# not protected from a hostile process. Run in a trusted test environment.
# Fixtures are retained; no path-based cleanup is performed.
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Windows is required.' }

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class SeiriFileHandleProbe {
    [StructLayout(LayoutKind.Sequential)] public struct US { public ushort Length, MaximumLength; public IntPtr Buffer; }
    [StructLayout(LayoutKind.Sequential)] public struct OA { public int Length; public IntPtr RootDirectory, ObjectName; public uint Attributes; public IntPtr SecurityDescriptor, SecurityQualityOfService; }
    [StructLayout(LayoutKind.Sequential)] public struct IO { public IntPtr Status; public UIntPtr Information; }
    [StructLayout(LayoutKind.Sequential)] public struct Info {
        public uint Attributes; public System.Runtime.InteropServices.ComTypes.FILETIME Creation, Access, Write;
        public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
    }
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("ntdll.dll")] static extern int NtCreateFile(out SafeFileHandle h, uint access, ref OA oa, out IO io, IntPtr size, uint attrs, uint share, uint disposition, uint options, IntPtr ea, uint eaLength);
    [DllImport("kernel32.dll", SetLastError=true)] public static extern bool GetFileInformationByHandle(SafeFileHandle h, out Info info);
    [DllImport("kernel32.dll", SetLastError=true)] public static extern bool ReadFile(SafeFileHandle h, byte[] data, uint count, out uint read, IntPtr overlapped);
    [DllImport("kernel32.dll", SetLastError=true)] public static extern bool SetFileInformationByHandle(SafeFileHandle h, int kind, ref byte data, uint length);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool MoveFileEx(string from, string to, uint flags);
    public static int Open(SafeFileHandle parent, string name, out SafeFileHandle h) {
        IntPtr text = Marshal.StringToHGlobalUni(name), obj = IntPtr.Zero;
        try {
            var str = new US { Length=(ushort)(name.Length*2), MaximumLength=(ushort)(name.Length*2), Buffer=text };
            obj=Marshal.AllocHGlobal(Marshal.SizeOf(typeof(US))); Marshal.StructureToPtr(str,obj,false);
            var oa=new OA { Length=Marshal.SizeOf(typeof(OA)), RootDirectory=parent.DangerousGetHandle(), ObjectName=obj, Attributes=0x40 }; IO io;
            // READ_DATA | READ_ATTRIBUTES | DELETE | SYNCHRONIZE; read-sharing only;
            // FILE_OPEN | FILE_NON_DIRECTORY_FILE | SYNCHRONOUS_IO | OPEN_REPARSE_POINT.
            return NtCreateFile(out h, 0x00110081, ref oa, out io, IntPtr.Zero, 0, 1, 1, 0x00200060, IntPtr.Zero, 0);
        } finally { if(obj!=IntPtr.Zero) Marshal.FreeHGlobal(obj); Marshal.FreeHGlobal(text); }
    }
}
'@

$rootPath = Join-Path ([IO.Path]::GetTempPath()) ('seiri-file-probe-' + [guid]::NewGuid().ToString('N'))
$path = Join-Path $rootPath 'skill.md'
$root = $null; $file = $null; $writer = $null; $deleter = $null
try {
    [IO.Directory]::CreateDirectory($rootPath) | Out-Null
    $fixture = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $bytes = [Text.Encoding]::UTF8.GetBytes('expected test bytes'); $fixture.Write($bytes, 0, $bytes.Length) } finally { $fixture.Dispose() }
    $root = [SeiriFileHandleProbe]::CreateFile($rootPath, [uint32]2147483648, 7, [IntPtr]::Zero, 3, 0x02000000, [IntPtr]::Zero)
    if ($root.IsInvalid) { throw "Cannot open fixture root: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    $writer = [SeiriFileHandleProbe]::CreateFile($path, [uint32]1073741824, 7, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    if ($writer.IsInvalid) { throw 'Cannot create competing fixture writer.' }
    $attempt = $null
    $status = [SeiriFileHandleProbe]::Open($root, 'skill.md', [ref]$attempt)
    if ($null -ne $attempt) { $attempt.Dispose() }
    if ($status -ne -1073741757) { throw "Expected sharing violation with existing writer: $status" }
    $writer.Dispose(); $writer = $null
    'PASS: relative open refuses an existing writable handle'
    $status = [SeiriFileHandleProbe]::Open($root, 'skill.md', [ref]$file)
    if ($status -ne 0 -or $file.IsInvalid) { throw "Relative open failed: $status" }
    $info = New-Object SeiriFileHandleProbe+Info
    if (-not [SeiriFileHandleProbe]::GetFileInformationByHandle($file, [ref]$info)) { throw 'Handle information failed.' }
    if (($info.Attributes -band 0x410) -ne 0 -or $info.Links -ne 1) { throw 'Unexpected directory, reparse point, or hard link.' }
    $buffer = New-Object byte[] 128; $read = [uint32]0
    if (-not [SeiriFileHandleProbe]::ReadFile($file, $buffer, $buffer.Length, [ref]$read, [IntPtr]::Zero)) { throw 'Handle read failed.' }
    if ([Text.Encoding]::UTF8.GetString($buffer, 0, $read) -ne 'expected test bytes') { throw 'Unexpected bytes.' }
    'PASS: relative open, handle metadata and bytes match'

    $writer = [SeiriFileHandleProbe]::CreateFile($path, [uint32]1073741824, 7, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    $errorCode = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    if (-not $writer.IsInvalid -or $errorCode -ne 32) { throw "Concurrent write was not refused: $errorCode" }
    $deleter = [SeiriFileHandleProbe]::CreateFile($path, 0x00010000, 7, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    $errorCode = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    if (-not $deleter.IsInvalid -or $errorCode -ne 32) { throw "Concurrent delete handle was not refused: $errorCode" }
    $moved = [SeiriFileHandleProbe]::MoveFileEx($path, (Join-Path $rootPath 'moved.md'), 0)
    $errorCode = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    if ($moved -or $errorCode -ne 32) { throw "Rename was not refused: $errorCode" }
    'PASS: later write, delete and rename opens are refused while held'

    $delete = [byte]1
    if (-not [SeiriFileHandleProbe]::SetFileInformationByHandle($file, 4, [ref]$delete, 1)) { throw "Handle delete failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    $file.Dispose(); $file = $null
    if (Test-Path -LiteralPath $path) { throw 'Fixture file still exists.' }
    'PASS: deletion of the verified handle succeeds after verification'
} finally {
    if ($null -ne $writer) { $writer.Dispose() }; if ($null -ne $deleter) { $deleter.Dispose() }
    if ($null -ne $file) { $file.Dispose() }; if ($null -ne $root) { $root.Dispose() }
    "Fixture retained: $rootPath"
}
