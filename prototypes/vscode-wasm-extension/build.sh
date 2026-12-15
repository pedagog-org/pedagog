#!/bin/sh
# Builds out/extension/ (the unpacked extension) and out/pedagog.spike-0.0.1.vsix.
# Needs only the repo's toolchain, the wasm-bindgen CLI (`cargo xtask web-test`
# installs it) and `zip`. No npm, wasm-pack or vsce.
set -eu
cd "$(dirname "$0")"

cargo build --profile web --target wasm32-unknown-unknown
wasm=target/wasm32-unknown-unknown/web

rm -rf out && mkdir -p out/vsix
cp -R extension out/vsix/extension
wasm-bindgen --target nodejs --no-typescript --out-dir out/vsix/extension/pkg "$wasm/pedagog_ext.wasm"
wasm-bindgen --target web --no-typescript --out-dir out/vsix/extension/webview "$wasm/pedagog_webview.wasm"

# A VSIX is a zip: extension/, extension.vsixmanifest and [Content_Types].xml.
cat > out/vsix/extension.vsixmanifest <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
  <Metadata>
    <Identity Language="en-US" Id="spike" Version="0.0.1" Publisher="pedagog" TargetPlatform="universal"/>
    <DisplayName>Pedagog (spike)</DisplayName>
    <Description xml:space="preserve">Throwaway: a Rust WebAssembly extension in code-server.</Description>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="^1.90.0"/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace"/>
    </Properties>
  </Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
  </Assets>
</PackageManifest>
EOF
cat > 'out/vsix/[Content_Types].xml' <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension=".json" ContentType="application/json"/>
  <Default Extension=".vsixmanifest" ContentType="text/xml"/>
  <Default Extension=".js" ContentType="application/javascript"/>
  <Default Extension=".wasm" ContentType="application/wasm"/>
  <Default Extension=".svg" ContentType="image/svg+xml"/>
</Types>
EOF
(cd out/vsix && zip -qr -9 ../pedagog.spike-0.0.1.vsix extension.vsixmanifest '[Content_Types].xml' extension)
cp -R out/vsix/extension out/extension

ls -l "$wasm/pedagog_ext.wasm" "$wasm/pedagog_webview.wasm" \
  out/extension/pkg/pedagog_ext_bg.wasm out/extension/webview/pedagog_webview_bg.wasm \
  out/pedagog.spike-0.0.1.vsix
