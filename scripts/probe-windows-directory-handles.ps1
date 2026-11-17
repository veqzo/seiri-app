# Synthetic Windows filesystem probe. This does not access agent configuration.
# Absolute-path fixture writes are not safe against an actively hostile process.
# Run only in a trusted test environment. Fixtures are deliberately retained.
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'This probe requires Windows.' }

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public static class SeiriDirectoryProbe {
    [StructLayout(LayoutKind.Sequential)] public struct UnicodeString {
        public ushort Length, MaximumLength;
        public IntPtr Buffer;
    }
    [StructLayout(LayoutKind.Sequential)] public struct ObjectAttributes {
        public int Length;
        public IntPtr RootDirectory, ObjectName;
        public uint Attributes;
        public IntPtr SecurityDescriptor, SecurityQualityOfService;
    }
    [StructLayout(LayoutKind.Sequential)] public struct IoStatus {
        public IntPtr Status;
        public UIntPtr Information;
    }
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    public static extern SafeFileHandle CreateFile(string path, uint access, uint share,
        IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("ntdll.dll")]
    private static extern int NtCreateFile(out SafeFileHandle handle, uint access,
        ref ObjectAttributes attributes, out IoStatus status, IntPtr size,
        uint fileAttributes, uint share, uint disposition, uint options, IntPtr ea, uint eaLength);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    public static extern bool MoveFileEx(string source, string target, uint flags);
    [DllImport("kernel32.dll", SetLastError=true)]
    public static extern bool SetFileInformationByHandle(SafeFileHandle handle,
        int infoClass, ref byte info, uint length);

    public static int CreateDirectory(SafeFileHandle parent, string name, out SafeFileHandle child) {
        IntPtr text = Marshal.StringToHGlobalUni(name), unicode = IntPtr.Zero;
        try {
            var str = new UnicodeString { Length = (ushort)(name.Length * 2),
                MaximumLength = (ushort)(name.Length * 2), Buffer = text };
            unicode = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(UnicodeString)));
            Marshal.StructureToPtr(str, unicode, false);
            var attributes = new ObjectAttributes { Length = Marshal.SizeOf(typeof(ObjectAttributes)),
                RootDirectory = parent.DangerousGetHandle(), ObjectName = unicode, Attributes = 0x40 };
            IoStatus status;
            // DELETE | SYNCHRONIZE | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY;
            // share read/write but not delete; FILE_CREATE | FILE_DIRECTORY_FILE | synchronous.
            return NtCreateFile(out child, 0x00110081, ref attributes, out status,
                IntPtr.Zero, 0, 3, 2, 0x21, IntPtr.Zero, 0);
        } finally {
            if (unicode != IntPtr.Zero) Marshal.FreeHGlobal(unicode);
            Marshal.FreeHGlobal(text);
        }
    }
}
'@

$rootPath = Join-Path ([IO.Path]::GetTempPath()) ('seiri-dir-probe-' + [guid]::NewGuid().ToString('N'))
$skillPath = Join-Path $rootPath 'skill'
$filePath = Join-Path $skillPath 'SKILL.md'
$movedFilePath = Join-Path $skillPath 'moved.md'
$junctionPath = Join-Path $rootPath 'junction'
$foreignPath = Join-Path $rootPath 'foreign'
$foreignFile = Join-Path $foreignPath 'marker.txt'
$root = $null
$child = $null
$file = $null
try {
    [IO.Directory]::CreateDirectory($rootPath) | Out-Null
    $root = [SeiriDirectoryProbe]::CreateFile($rootPath, [uint32]2147483648, 7,
        [IntPtr]::Zero, 3, 0x02000000, [IntPtr]::Zero)
    if ($root.IsInvalid) { throw "Open root failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    $status = [SeiriDirectoryProbe]::CreateDirectory($root, 'skill', [ref]$child)
    if ($status -ne 0 -or $child.IsInvalid) { throw "Exclusive create failed: $status" }

    $collisionHandle = $null
    $collision = [SeiriDirectoryProbe]::CreateDirectory($root, 'skill', [ref]$collisionHandle)
    if ($collision -ne -1073741771) { throw "Unexpected collision status: $collision" }
    'PASS: exclusive creation returns a handle and rejects an existing name'

    $moved = [SeiriDirectoryProbe]::MoveFileEx($skillPath, (Join-Path $rootPath 'moved'), 0)
    $moveError = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    if ($moved -or $moveError -ne 32) { throw "Held-handle rename was not blocked as expected: $moveError" }
    'PASS: held directory handle blocks a rename without delete sharing'

    [IO.Directory]::CreateDirectory($foreignPath) | Out-Null
    [IO.File]::WriteAllText($foreignFile, 'foreign sentinel')
    New-Item -ItemType Junction -Path $junctionPath -Target $foreignPath | Out-Null
    $junctionHandle = $null
    $collision = [SeiriDirectoryProbe]::CreateDirectory($root, 'junction', [ref]$junctionHandle)
    if ($collision -ne -1073741771) { throw "Unexpected junction collision status: $collision" }
    if ([IO.File]::ReadAllText($foreignFile) -ne 'foreign sentinel') { throw 'Junction target changed' }
    'PASS: existing junction is rejected and its target remains unchanged'

    [IO.File]::WriteAllText($filePath, 'synthetic skill')
    $delete = [byte]1
    $removed = [SeiriDirectoryProbe]::SetFileInformationByHandle($child, 4, [ref]$delete, 1)
    $deleteError = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    if ($removed -or $deleteError -ne 145) { throw "Nonempty directory delete result was unexpected: $deleteError" }
    'PASS: handle-based deletion refuses a nonempty directory'

    $file = [SeiriDirectoryProbe]::CreateFile($filePath, 0x00010080, 7,
        [IntPtr]::Zero, 3, 0x00200000, [IntPtr]::Zero)
    if ($file.IsInvalid) { throw "Open synthetic file failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    if (-not [SeiriDirectoryProbe]::MoveFileEx($filePath, $movedFilePath, 0)) { throw "File swap setup failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [IO.File]::WriteAllText($filePath, 'replacement sentinel')
    if (-not [SeiriDirectoryProbe]::SetFileInformationByHandle($file, 4, [ref]$delete, 1)) { throw "File handle deletion failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    $file.Dispose(); $file = $null
    if (Test-Path -LiteralPath $movedFilePath) { throw 'Original file still exists' }
    if ([IO.File]::ReadAllText($filePath) -ne 'replacement sentinel') { throw 'Replacement was modified' }
    'PASS: deleting the opened file after a name swap preserves the replacement'
    $emptyHandle = $null
    $emptyStatus = [SeiriDirectoryProbe]::CreateDirectory($root, 'empty', [ref]$emptyHandle)
    if ($emptyStatus -ne 0 -or $emptyHandle.IsInvalid) { throw "Empty directory creation failed: $emptyStatus" }
    try {
        if (-not [SeiriDirectoryProbe]::SetFileInformationByHandle($emptyHandle, 4, [ref]$delete, 1)) { throw "Directory handle deletion failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    } finally { $emptyHandle.Dispose() }
    if (Test-Path -LiteralPath (Join-Path $rootPath 'empty')) { throw 'Empty synthetic directory still exists' }
    'PASS: delete empty directory through its handle'
} finally {
    if ($null -ne $file) { $file.Dispose() }
    if ($null -ne $child) { $child.Dispose() }
    if ($null -ne $root) { $root.Dispose() }
    "Fixture retained: $rootPath"
}
