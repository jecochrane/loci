# LOCI demo recording for VHS (https://github.com/charmbracelet/vhs).
#
# Render from the repository root on Windows with PowerShell 7:
#   vhs docs/demo/demo.tape
#
# Requires vhs, ttyd, ffmpeg, Git, and loci on PATH. The hidden setup uses a
# throwaway C:\Users\Public\loci-demo folder and a demo profile with terminal,
# Neovim, and launch integrations disabled, so your real workspaces, profiles,
# and settings are not touched. The output is written under target/, which is
# not committed.

Output target/demo/loci-demo.gif

Set Shell "pwsh"
Set FontSize 16
Set Width 1280
Set Height 760
Set Padding 20
Set TypingSpeed 45ms

Hide
Type `$demo = "$env:PUBLIC\loci-demo"; Remove-Item $demo -Recurse -Force -ErrorAction Ignore`
Enter
Type `git init -q -b main "$demo\code\app"; Set-Content "$demo\code\app\README.md" '# app'`
Enter
Type `git -C "$demo\code\app" add .; git -C "$demo\code\app" -c user.name=Demo -c user.email=demo@example.com commit -qm 'Initial commit'`
Enter
Type `@{ schema_version = 2; default_profile = 'demo'; profiles = @{ demo = @{ neovim = $false; terminal_profile = $false; open_workspace = $false; fetch = $false } } } | ConvertTo-Json -Depth 4 | Set-Content "$demo\profiles.json"`
Enter
Type `$env:LOCI_CONFIG = "$demo\profiles.json"; $lociExe = (Get-Command loci -CommandType Application | Select-Object -First 1).Source`
Enter
Type `function loci { & $lociExe @args --code-root "$demo\code" --work-root "$demo\work" }`
Enter
Type `Set-PSReadLineOption -PredictionSource None; Set-Location $demo; function prompt { 'PS> ' }; Clear-Host`
Enter
Sleep 1s
Show

# Create a workspace: a Git worktree on its own branch, plus agent guidance.
Type "loci new demo --active-repo app"
Sleep 500ms
Enter
Sleep 4s

Type "loci get"
Sleep 500ms
Enter
Sleep 3s

Hide
Type "Clear-Host"
Enter
Show

# Switch branches inside the worktree with plain Git.
Type "git -C work\demo\app switch -c feature/login"
Sleep 500ms
Enter
Sleep 2s

Type "loci get demo --detailed"
Sleep 500ms
Enter
Sleep 5s

Hide
Type "Clear-Host"
Enter
Show

# Remove the workspace. A switched branch is preserved, with the reason shown.
Type "loci remove demo --quiet"
Sleep 500ms
Enter
Sleep 5s

Hide
Type `Set-Location $env:PUBLIC; Remove-Item $demo -Recurse -Force -ErrorAction Ignore`
Enter
