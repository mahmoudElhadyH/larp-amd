#requires -Version 5.1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase, System.Windows.Forms

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$profilePath = Join-Path $root 'launcher-profile.json'
$defaults = [ordered]@{
  CacheDir = 'C:\LARP-SSD-Cache'
  CacheGiB = 20
  IoMode = 'auto'
  ReadAhead = 'full'
  RawCache = $true
}
if (Test-Path $profilePath) {
  try {
    $saved = Get-Content $profilePath -Raw | ConvertFrom-Json
    foreach ($key in $defaults.Keys) { if ($null -ne $saved.$key) { $defaults[$key] = $saved.$key } }
  } catch { }
}

[xml]$xaml = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="LARP • HYDRA CONTROL" Height="690" Width="980" MinHeight="650" MinWidth="900"
        WindowStartupLocation="CenterScreen" Background="#0B1020" Foreground="#EAF0FF"
        FontFamily="Segoe UI" ResizeMode="CanResize">
  <Window.Resources>
    <Style TargetType="TextBlock"><Setter Property="Foreground" Value="#EAF0FF"/></Style>
    <Style TargetType="Button">
      <Setter Property="Foreground" Value="#F5F7FF"/><Setter Property="Background" Value="#202B43"/>
      <Setter Property="BorderBrush" Value="#344563"/><Setter Property="Padding" Value="14,10"/>
      <Setter Property="FontWeight" Value="SemiBold"/><Setter Property="Cursor" Value="Hand"/>
      <Setter Property="Margin" Value="0,5,0,5"/>
    </Style>
    <Style TargetType="ComboBox"><Setter Property="Background" Value="#18243A"/><Setter Property="Foreground" Value="#101827"/><Setter Property="Padding" Value="8"/></Style>
    <Style TargetType="TextBox"><Setter Property="Background" Value="#121C30"/><Setter Property="Foreground" Value="#EAF0FF"/><Setter Property="BorderBrush" Value="#344563"/><Setter Property="Padding" Value="10"/></Style>
    <Style TargetType="CheckBox"><Setter Property="Foreground" Value="#D9E3F7"/><Setter Property="Margin" Value="0,8"/></Style>
  </Window.Resources>
  <Grid Margin="28">
    <Grid.RowDefinitions><RowDefinition Height="Auto"/><RowDefinition Height="*"/><RowDefinition Height="Auto"/></Grid.RowDefinitions>
    <Grid.ColumnDefinitions><ColumnDefinition Width="1.35*"/><ColumnDefinition Width="1*"/></Grid.ColumnDefinitions>
    <StackPanel Grid.Row="0" Grid.ColumnSpan="2" Margin="0,0,0,22">
      <TextBlock Text="LARP  /  HYDRA CONTROL" FontSize="13" Foreground="#65D6C4" FontWeight="Bold" />
      <TextBlock Text="Game launcher" FontSize="34" FontWeight="Bold" Margin="0,5,0,2"/>
      <TextBlock Text="HDD streaming • SSD cache • intelligent storage profile" FontSize="14" Foreground="#91A2BF"/>
    </StackPanel>
    <Border Grid.Row="1" Grid.Column="0" Background="#121C30" CornerRadius="18" Padding="22" Margin="0,0,14,0" BorderBrush="#253550" BorderThickness="1">
      <StackPanel>
        <TextBlock Text="STORAGE PROFILE" FontSize="12" Foreground="#65D6C4" FontWeight="Bold"/>
        <TextBlock Text="SSD cache location" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <DockPanel><TextBox x:Name="CacheDir" MinWidth="260"/><Button x:Name="Browse" Content="Browse" Margin="8,0,0,0" Padding="12,7"/></DockPanel>
        <TextBlock Text="Maximum cache size" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <ComboBox x:Name="CacheSize"><ComboBoxItem Content="8 GiB"/><ComboBoxItem Content="12 GiB"/><ComboBoxItem Content="16 GiB"/><ComboBoxItem Content="20 GiB"/><ComboBoxItem Content="24 GiB"/></ComboBox>
        <TextBlock Text="Disk I/O mode" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <ComboBox x:Name="IoMode"><ComboBoxItem Content="Auto (recommended)"/><ComboBoxItem Content="Direct I/O"/><ComboBoxItem Content="Buffered"/></ComboBox>
        <TextBlock Text="Read-ahead" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <ComboBox x:Name="ReadAhead"><ComboBoxItem Content="Full"/><ComboBoxItem Content="Selective"/><ComboBoxItem Content="Off"/></ComboBox>
        <CheckBox x:Name="RawCache" Content="Cache eligible raw HDD reads on SSD"/>
      </StackPanel>
    </Border>
    <Border Grid.Row="1" Grid.Column="1" Background="#121C30" CornerRadius="18" Padding="22" Margin="14,0,0,0" BorderBrush="#253550" BorderThickness="1">
      <StackPanel>
        <TextBlock Text="SYSTEM STATUS" FontSize="12" Foreground="#65D6C4" FontWeight="Bold"/>
        <TextBlock Text="Ready to launch" FontSize="23" FontWeight="Bold" Margin="0,16,0,4"/>
        <TextBlock x:Name="Status" Text="Choose your SSD cache folder and storage profile." Foreground="#91A2BF" TextWrapping="Wrap" Margin="0,0,0,18"/>
        <Border Background="#0B1426" CornerRadius="12" Padding="15">
          <StackPanel>
            <TextBlock Text="ACTIVE FEATURES" Foreground="#65D6C4" FontWeight="Bold" FontSize="11"/>
            <TextBlock Text="• HDD-aware request scheduling" Margin="0,10,0,0"/>
            <TextBlock Text="• Bounded RAM read-ahead"/>
            <TextBlock Text="• Persistent SSD stream cache"/>
            <TextBlock Text="• Direct I/O with safe fallback"/>
            <TextBlock Text="• Cache free-space protection"/>
          </StackPanel>
        </Border>
        <TextBlock Text="The first launch may populate the cache. Repeat runs can benefit from cached data." Foreground="#91A2BF" TextWrapping="Wrap" Margin="0,18,0,0"/>
        <Button x:Name="Launch" Content="▶   LAUNCH LARP" Background="#087F75" BorderBrush="#0AA995" FontSize="16" Padding="18,16" Margin="0,28,0,0"/>
        <Button x:Name="OpenFolder" Content="Open cache folder"/>
      </StackPanel>
    </Border>
    <DockPanel Grid.Row="2" Grid.ColumnSpan="2" Margin="0,18,0,0">
      <TextBlock Text="LARP AMD  •  HYDRA STORAGE EDITION" Foreground="#647895" VerticalAlignment="Center"/>
      <TextBlock Text="Local settings only" Foreground="#647895" HorizontalAlignment="Right"/>
    </DockPanel>
  </Grid>
</Window>
'@
$reader = New-Object System.Xml.XmlNodeReader $xaml
$window = [Windows.Markup.XamlReader]::Load($reader)
foreach ($name in 'CacheDir','Browse','CacheSize','IoMode','ReadAhead','RawCache','Status','Launch','OpenFolder') {
  Set-Variable -Name $name -Value $window.FindName($name) -Scope Script
}
$CacheDir.Text = [string]$defaults.CacheDir
$CacheSize.SelectedIndex = [Math]::Max(0, [Array]::IndexOf(@(8,12,16,20,24), [int]$defaults.CacheGiB))
$IoMode.SelectedIndex = switch ([string]$defaults.IoMode) { 'direct' {1} 'buffered' {2} default {0} }
$ReadAhead.SelectedIndex = switch ([string]$defaults.ReadAhead) { 'soft' {1} 'off' {2} default {0} }
$RawCache.IsChecked = [bool]$defaults.RawCache

$Browse.Add_Click({
  $dialog = New-Object System.Windows.Forms.FolderBrowserDialog
  $dialog.Description = 'Choose an SSD folder for the LARP stream cache'
  if (Test-Path $CacheDir.Text) { $dialog.SelectedPath = $CacheDir.Text }
  if ($dialog.ShowDialog() -eq 'OK') { $CacheDir.Text = $dialog.SelectedPath }
})
$OpenFolder.Add_Click({
  if (-not (Test-Path $CacheDir.Text)) { New-Item -ItemType Directory -Path $CacheDir.Text -Force | Out-Null }
  Start-Process explorer.exe -ArgumentList ('"{0}"' -f $CacheDir.Text)
})
$Launch.Add_Click({
  $entry = Join-Path $root 'launcher-hdd-ssd.cmd'
  if (-not (Test-Path $entry)) {
    [System.Windows.MessageBox]::Show('launcher-hdd-ssd.cmd was not found beside this launcher.','LARP Launcher','OK','Error') | Out-Null
    return
  }
  $drive = [IO.Path]::GetPathRoot([IO.Path]::GetFullPath($CacheDir.Text))
  $disk = Get-CimInstance Win32_LogicalDisk -Filter ("DeviceID='{0}'" -f $drive.TrimEnd('\')) -ErrorAction SilentlyContinue
  if ($disk -and $disk.DriveType -eq 3 -and $disk.FreeSpace -lt 5GB) {
    $answer = [System.Windows.MessageBox]::Show('The selected cache drive has less than 5 GiB free. Continue?','Low disk space','YesNo','Warning')
    if ($answer -ne 'Yes') { return }
  }
  $size = [int](@(8,12,16,20,24)[$CacheSize.SelectedIndex])
  $io = @('auto','direct','buffered')[$IoMode.SelectedIndex]
  $ra = @('full','soft','off')[$ReadAhead.SelectedIndex]
  $profile = [ordered]@{CacheDir=$CacheDir.Text;CacheGiB=$size;IoMode=$io;ReadAhead=$ra;RawCache=[bool]$RawCache.IsChecked}
  $profile | ConvertTo-Json | Set-Content -Path $profilePath -Encoding UTF8
  $env:LARP_DSTORAGE_CACHE_DIR = $profile.CacheDir
  $env:LARP_DSTORAGE_CACHE_GB = [string]$profile.CacheGiB
  $env:LARP_DSTORAGE_CACHE = '1'
  $env:LARP_DSTORAGE_IO = $profile.IoMode
  $env:LARP_DSTORAGE_READAHEAD = $profile.ReadAhead
  $env:LARP_DSTORAGE_RAW_CACHE = if ($profile.RawCache) {'1'} else {'0'}
  $env:LARP_DSTORAGE_RAW_CACHE_MAX_MB = '4'
  $env:LARP_DSTORAGE_HDD_MODE = 'auto'
  $env:LARP_DSTORAGE_WORKERS = '4'
  $env:LARP_DSTORAGE_HDD_WORKERS = '3'
  $env:LARP_DSTORAGE_FILE_READS = '1'
  $env:LARP_DSTORAGE_PRIORITY = '-1'
  try {
    New-Item -ItemType Directory -Path $profile.CacheDir -Force | Out-Null
    $Status.Text = 'Launching with the selected storage profile…'
    $window.Hide()
    $process = Start-Process -FilePath $env:ComSpec -ArgumentList @('/c', ('"{0}"' -f $entry)) -WorkingDirectory $root -Wait -PassThru
    $Status.Text = "Game launcher exited with code $($process.ExitCode)."
  } catch {
    $Status.Text = "Launch failed: $($_.Exception.Message)"
    [System.Windows.MessageBox]::Show($Status.Text,'LARP Launcher','OK','Error') | Out-Null
  } finally { $window.Show(); $window.Activate() }
})
$window.ShowDialog() | Out-Null
