// Source inventory and Windows release staging. Keep data, caches and toolchains out of the archive.
import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmdirSync, writeFileSync } from 'node:fs'
import { sourceFiles } from './source-files.mjs'
import { basename, isAbsolute, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const root = realpathSync(fileURLToPath(new URL('..', import.meta.url)))
process.chdir(root)
const readJson = path => JSON.parse(readFileSync(path, 'utf8'))
const local = path => {
  const rel = relative(root, realpathSync(path))
  assert(!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep), '路径不属于本项目 ' + path)
}
const sourceOnly = process.argv.includes('--source')
const forArchive = sourceOnly || process.argv.includes('--stage')
const files = sourceFiles(root, { forArchive })
for (const file of files) local(file)
const lock = readJson('package-lock.json')
for (const [name,dep] of Object.entries(lock.packages)) {
  assert(!/(?:^|\/)(?:@esbuild|esbuild|@wailsio)(?:\/|$)/.test(name), '不支持的构建依赖 ' + name)
  assert(!dep.link && !dep.resolved?.startsWith('file:'), '意外的 npm 本地依赖 ' + name)
}
const metadata = JSON.parse(execFileSync('cargo',['metadata','--format-version','1','--locked','--offline','--no-deps'],{encoding:'utf8'}))
for (const pkg of metadata.packages) {
  local(pkg.manifest_path)
  const manifest = relative(root, pkg.manifest_path).split(sep).join('/')
  assert(files.includes(manifest), '源码包缺少工作区清单 ' + manifest)
  assert.equal(pkg.license, lock.packages[''].license)
  for (const dep of pkg.dependencies) if (dep.path) local(dep.path)
}
const { version, license } = readJson('package.json')
assert.equal(license, lock.packages[''].license)
const tauri = readJson('src-tauri/tauri.conf.json')
const app = metadata.packages.find(p=>p.name === 'mercury-rust')
assert.equal(version, tauri.version)
assert.equal(version, app.version)
assert.equal(version, lock.version)
assert.equal(version, lock.packages[''].version)
assert.equal(tauri.mainBinaryName, tauri.productName)
assert.equal(tauri.app.windows.find(window=>window.label === 'main').title, tauri.productName)
console.log('已核对 ' + files.length + ' 个项目文件和 ' + metadata.packages.length + ' 个 Rust 工作区包，版本 ' + version)

if (forArchive) {
  assert(process.platform === 'win32' && process.arch === 'x64', '打包脚本要求 Windows x64')
  const out = sourceOnly ? join('artifacts', 'source') : 'artifacts'
  mkdirSync(out, { recursive: true })
  const stage = mkdtempSync(join(out, '.stage-'))
  const prefix = tauri.productName + '-' + version
  const archive = join(stage, prefix + '-source.zip')
  const binaries = []
  if (!sourceOnly) {
    const dir = join(metadata.target_directory, 'release')
    const exe = join(stage, tauri.mainBinaryName + '.exe')
    const installer = join(stage, prefix + '-x64-setup.exe')
    const setup = tauri.productName + '_' + version + '_x64-setup.exe'
    copyFileSync(join(dir, tauri.mainBinaryName + '.exe'), exe)
    copyFileSync(join(dir, 'bundle', 'nsis', setup), installer)
    binaries.push(exe, installer)
  }
  // Windows bsdtar reads -T using the system code page. Pass an explicit JSON
  // list on stdin to the built-in .NET ZIP writer, using UTF-8 throughout.
  const zip = String.raw`
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$inputReader = [IO.StreamReader]::new([Console]::OpenStandardInput(), [Text.Encoding]::UTF8)
try { $request = ConvertFrom-Json -InputObject ($inputReader.ReadToEnd()) } finally { $inputReader.Dispose() }
foreach ($path in $request.binaries) {
  $info = (Get-Item -LiteralPath $path).VersionInfo
  if ($info.ProductName -cne $request.productName -or $info.ProductVersion -cne $request.version) {
    throw ("Unexpected release metadata for {0}: {1} {2}" -f $path, $info.ProductName, $info.ProductVersion)
  }
}
$zip = [IO.Compression.ZipFile]::Open($request.archive, [IO.Compression.ZipArchiveMode]::Create, [Text.Encoding]::UTF8)
try {
  foreach ($file in $request.files) {
    if ($null -eq $file.path) {
      [void]$zip.CreateEntry($file.name)
    } else {
      [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $file.path, $file.name, [IO.Compression.CompressionLevel]::Optimal)
    }
  }
} finally { $zip.Dispose() }
$reader = [IO.Compression.ZipFile]::OpenRead($request.archive)
$sha = [Security.Cryptography.SHA256]::Create()
try {
  $items = foreach ($entry in $reader.Entries) {
    $stream = $entry.Open()
    try {
      $hash = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '').ToLowerInvariant()
      [PSCustomObject]@{ name=$entry.FullName; hash=$hash }
    } finally { $stream.Dispose() }
  }
  [Console]::Write((ConvertTo-Json -InputObject @($items) -Compress))
} finally { $reader.Dispose(); $sha.Dispose() }
`
  const cmd = ['-NoLogo','-NoProfile','-NonInteractive','-Command',zip]
  const digest = path => createHash('sha256').update(readFileSync(path)).digest('hex')
  function createArchive(archive, files, binaries = []) {
    const entries = JSON.parse(execFileSync('powershell.exe',cmd,{
      input:JSON.stringify({archive,files,binaries,productName:tauri.productName,version}),encoding:'utf8',windowsHide:true,
    }))
    assert.deepEqual(entries.map(item=>item.name),files.map(file=>file.name))
    for (const [index, {name,path}] of files.entries()) {
      const expected = path === null ? createHash('sha256').digest('hex') : digest(path)
      assert.equal(entries[index].hash, expected, basename(archive) + ' 内容不一致 ' + name)
    }
    return entries.length
  }
  let count = createArchive(archive, files.map(name => ({ name, path: name })), binaries)
  const outputs = [...binaries, archive]
  if (!sourceOnly) {
    const portable = join(stage, prefix + '-x64-portable.zip')
    const [exe] = binaries
    // Never copy the marker or data from a local installation.
    count += createArchive(portable, [{ name: basename(exe), path: exe }, { name: '.portable', path: null }])
    outputs.push(portable)
  }
  const sums = join(stage,'SHA256SUMS.txt')
  writeFileSync(sums, outputs.map(path=>digest(path)+'  '+basename(path)).join('\n')+'\n')
  const dest = path => join(out, basename(path))
  for (const path of [...outputs,sums]) renameSync(path,dest(path))
  rmdirSync(stage)
  console.log('已逐项校验 ' + count + ' 个 ZIP 条目并生成 ' + outputs.map(dest).join('、'))
}
