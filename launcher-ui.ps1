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
        Title="LARP • HYDRA CONTROL" Height="720" Width="1020" MinHeight="670" MinWidth="920"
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
    <Grid Grid.Row="0" Grid.ColumnSpan="2" Margin="0,0,0,22">
      <Grid.ColumnDefinitions><ColumnDefinition Width="*"/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
      <StackPanel Grid.Column="0">
        <TextBlock x:Name="Brand" Text="LARP  /  HYDRA CONTROL" FontSize="13" Foreground="#65D6C4" FontWeight="Bold"/>
        <TextBlock x:Name="MainTitle" Text="Game launcher" FontSize="34" FontWeight="Bold" Margin="0,5,0,2"/>
        <TextBlock x:Name="Subtitle" Text="HDD streaming • SSD cache • intelligent storage profile" FontSize="14" Foreground="#91A2BF"/>
        <TextBlock x:Name="CreatorCredit" Text="Created by Mahmoud Abdelhady Mahmoud" Foreground="#65D6C4" FontSize="12" Margin="0,8,0,0"/>
      </StackPanel>
      <StackPanel Grid.Column="1" VerticalAlignment="Top" Width="130">
        <TextBlock x:Name="LanguageLabel" Text="LANGUAGE" FontSize="11" Foreground="#91A2BF" Margin="0,0,0,5"/>
        <ComboBox x:Name="Language" SelectedIndex="0">
          <ComboBoxItem Content="English"/>
          <ComboBoxItem Content="العربية"/>
        </ComboBox>
      </StackPanel>
    </Grid>
    <Border Grid.Row="1" Grid.Column="0" Background="#121C30" CornerRadius="18" Padding="22" Margin="0,0,14,0" BorderBrush="#253550" BorderThickness="1">
      <StackPanel>
        <TextBlock x:Name="StorageHeader" Text="STORAGE PROFILE" FontSize="12" Foreground="#65D6C4" FontWeight="Bold"/>
        <TextBlock x:Name="CacheLocationLabel" Text="SSD cache location" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <DockPanel><TextBox x:Name="CacheDir" MinWidth="260"/><Button x:Name="Browse" Content="Browse" Margin="8,0,0,0" Padding="12,7"/></DockPanel>
        <TextBlock x:Name="CacheSizeLabel" Text="Maximum cache size" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <ComboBox x:Name="CacheSize"><ComboBoxItem Content="8 GiB"/><ComboBoxItem Content="12 GiB"/><ComboBoxItem Content="16 GiB"/><ComboBoxItem Content="20 GiB"/><ComboBoxItem Content="24 GiB"/></ComboBox>
        <TextBlock x:Name="IoLabel" Text="Disk I/O mode" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <ComboBox x:Name="IoMode"><ComboBoxItem Content="Auto (recommended)"/><ComboBoxItem Content="Direct I/O"/><ComboBoxItem Content="Buffered"/></ComboBox>
        <TextBlock x:Name="ReadAheadLabel" Text="Read-ahead" FontSize="15" FontWeight="SemiBold" Margin="0,18,0,8"/>
        <ComboBox x:Name="ReadAhead"><ComboBoxItem Content="Full"/><ComboBoxItem Content="Selective"/><ComboBoxItem Content="Off"/></ComboBox>
        <CheckBox x:Name="RawCache" Content="Cache eligible raw HDD reads on SSD"/>
      </StackPanel>
    </Border>
    <Border Grid.Row="1" Grid.Column="1" Background="#121C30" CornerRadius="18" Padding="22" Margin="14,0,0,0" BorderBrush="#253550" BorderThickness="1">
      <StackPanel>
        <TextBlock x:Name="SystemHeader" Text="SYSTEM STATUS" FontSize="12" Foreground="#65D6C4" FontWeight="Bold"/>
        <TextBlock x:Name="ReadyTitle" Text="Ready to launch" FontSize="23" FontWeight="Bold" Margin="0,16,0,4"/>
        <TextBlock x:Name="Status" Text="Choose your SSD cache folder and storage profile." Foreground="#91A2BF" TextWrapping="Wrap" Margin="0,0,0,18"/>
        <Border Background="#0B1426" CornerRadius="12" Padding="15">
          <StackPanel>
            <TextBlock x:Name="FeaturesHeader" Text="ACTIVE FEATURES" Foreground="#65D6C4" FontWeight="Bold" FontSize="11"/>
            <TextBlock x:Name="Feature1" Text="• HDD-aware request scheduling" Margin="0,10,0,0"/>
            <TextBlock x:Name="Feature2" Text="• Bounded RAM read-ahead"/>
            <TextBlock x:Name="Feature3" Text="• Persistent SSD stream cache"/>
            <TextBlock x:Name="Feature4" Text="• Direct I/O with safe fallback"/>
            <TextBlock x:Name="Feature5" Text="• Cache free-space protection"/>
          </StackPanel>
        </Border>
        <TextBlock x:Name="CacheHint" Text="The first launch may populate the cache. Repeat runs can benefit from cached data." Foreground="#91A2BF" TextWrapping="Wrap" Margin="0,18,0,0"/>
        <Button x:Name="Launch" Content="▶   LAUNCH LARP" Background="#087F75" BorderBrush="#0AA995" FontSize="16" Padding="18,16" Margin="0,28,0,0"/>
        <Button x:Name="OpenFolder" Content="Open cache folder"/>
      </StackPanel>
    </Border>
    <DockPanel Grid.Row="2" Grid.ColumnSpan="2" Margin="0,18,0,0">
      <TextBlock x:Name="FooterBrand" Text="LARP AMD  •  HYDRA STORAGE EDITION" Foreground="#647895" VerticalAlignment="Center"/>
      <TextBlock x:Name="FooterNote" Text="Local settings only" Foreground="#647895" HorizontalAlignment="Right"/>
    </DockPanel>
  </Grid>
</Window>
'@
$reader = New-Object System.Xml.XmlNodeReader $xaml
$window = [Windows.Markup.XamlReader]::Load($reader)
foreach ($name in 'CacheDir','Browse','CacheSize','IoMode','ReadAhead','RawCache','Status','Launch','OpenFolder','Language','Brand','MainTitle','Subtitle','LanguageLabel','StorageHeader','CacheLocationLabel','CacheSizeLabel','IoLabel','ReadAheadLabel','SystemHeader','ReadyTitle','FeaturesHeader','Feature1','Feature2','Feature3','Feature4','Feature5','CacheHint','FooterBrand','FooterNote','CreatorCredit') {
  Set-Variable -Name $name -Value $window.FindName($name) -Scope Script
}
$CacheDir.Text = [string]$defaults.CacheDir
$CacheSize.SelectedIndex = [Math]::Max(0, [Array]::IndexOf(@(8,12,16,20,24), [int]$defaults.CacheGiB))
$IoMode.SelectedIndex = switch ([string]$defaults.IoMode) { 'direct' {1} 'buffered' {2} default {0} }
$ReadAhead.SelectedIndex = switch ([string]$defaults.ReadAhead) { 'soft' {1} 'off' {2} default {0} }
$RawCache.IsChecked = [bool]$defaults.RawCache

$script:CurrentLanguage = 'en'
function Set-LauncherLanguage([string]$LanguageCode) {
  $ar = $LanguageCode -eq 'ar'
  $window.FlowDirection = if ($ar) { [System.Windows.FlowDirection]::RightToLeft } else { [System.Windows.FlowDirection]::LeftToRight }
  $window.Language = [System.Windows.Markup.XmlLanguage]::GetLanguage($(if ($ar) {'ar-EG'} else {'en-US'}))
  if ($ar) {
    $CreatorCredit.Text='إعداد وتطوير: محمود عبدالهادي محمود'
    $Brand.Text='LARP  /  HYDRA CONTROL'; $MainTitle.Text='مشغّل اللعبة'
    $Subtitle.Text='بث الملفات من HDD • كاش SSD • إعدادات تخزين ذكية'
    $LanguageLabel.Text='اللغة'; $StorageHeader.Text='إعدادات التخزين'
    $CacheLocationLabel.Text='مكان كاش SSD'; $Browse.Content='استعراض'
    $CacheSizeLabel.Text='الحد الأقصى لحجم الكاش'; $IoLabel.Text='وضع نقل البيانات'
    $IoMode.Items[0].Content='تلقائي (موصى به)'; $IoMode.Items[1].Content='Direct I/O'; $IoMode.Items[2].Content='Buffered'
    $ReadAheadLabel.Text='القراءة المسبقة'
    $ReadAhead.Items[0].Content='كامل'; $ReadAhead.Items[1].Content='انتقائي'; $ReadAhead.Items[2].Content='إيقاف'
    $RawCache.Content='حفظ قراءات HDD الخام المؤهلة على SSD'
    $SystemHeader.Text='حالة النظام'; $ReadyTitle.Text='جاهز للتشغيل'
    $Status.Text='اختر مكان كاش SSD وإعدادات التخزين.'
    $FeaturesHeader.Text='المميزات المفعّلة'
    $Feature1.Text='• جدولة ذكية لطلبات HDD'; $Feature2.Text='• قراءة مسبقة محدودة في RAM'
    $Feature3.Text='• كاش دائم على SSD'; $Feature4.Text='• Direct I/O مع رجوع آمن'
    $Feature5.Text='• حماية المساحة الحرة للكاش'
    $CacheHint.Text='قد يتم ملء الكاش أثناء التشغيل الأول. وقد تستفيد مرات التشغيل التالية من البيانات المخزنة.'
    $Launch.Content='▶   تشغيل LARP'; $OpenFolder.Content='فتح مجلد الكاش'
    $FooterBrand.Text='LARP AMD  •  إصدار HYDRA للتخزين'; $FooterNote.Text='الإعدادات محفوظة محليًا'
  } else {
    $CreatorCredit.Text='Created by Mahmoud Abdelhady Mahmoud'
    $Brand.Text='LARP  /  HYDRA CONTROL'; $MainTitle.Text='Game launcher'
    $Subtitle.Text='HDD streaming • SSD cache • intelligent storage profile'
    $LanguageLabel.Text='LANGUAGE'; $StorageHeader.Text='STORAGE PROFILE'
    $CacheLocationLabel.Text='SSD cache location'; $Browse.Content='Browse'
    $CacheSizeLabel.Text='Maximum cache size'; $IoLabel.Text='Disk I/O mode'
    $IoMode.Items[0].Content='Auto (recommended)'; $IoMode.Items[1].Content='Direct I/O'; $IoMode.Items[2].Content='Buffered'
    $ReadAheadLabel.Text='Read-ahead'
    $ReadAhead.Items[0].Content='Full'; $ReadAhead.Items[1].Content='Selective'; $ReadAhead.Items[2].Content='Off'
    $RawCache.Content='Cache eligible raw HDD reads on SSD'
    $SystemHeader.Text='SYSTEM STATUS'; $ReadyTitle.Text='Ready to launch'
    $Status.Text='Choose your SSD cache folder and storage profile.'
    $FeaturesHeader.Text='ACTIVE FEATURES'
    $Feature1.Text='• HDD-aware request scheduling'; $Feature2.Text='• Bounded RAM read-ahead'
    $Feature3.Text='• Persistent SSD stream cache'; $Feature4.Text='• Direct I/O with safe fallback'
    $Feature5.Text='• Cache free-space protection'
    $CacheHint.Text='The first launch may populate the cache. Repeat runs can benefit from cached data.'
    $Launch.Content='▶   LAUNCH LARP'; $OpenFolder.Content='Open cache folder'
    $FooterBrand.Text='LARP AMD  •  HYDRA STORAGE EDITION'; $FooterNote.Text='Local settings only'
  }
  $script:CurrentLanguage = $LanguageCode
}
$Language.Add_SelectionChanged({
  if ($Language.SelectedIndex -eq 1) { Set-LauncherLanguage 'ar' } else { Set-LauncherLanguage 'en' }
})
Set-LauncherLanguage 'en'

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
    $Status.Text = if ($script:CurrentLanguage -eq 'ar') {'جاري تشغيل اللعبة بالإعدادات المحددة…'} else {'Launching with the selected storage profile…'}
    $window.Hide()
    $process = Start-Process -FilePath $env:ComSpec -ArgumentList @('/c', ('"{0}"' -f $entry)) -WorkingDirectory $root -Wait -PassThru
    $Status.Text = if ($script:CurrentLanguage -eq 'ar') {"انتهى المشغّل برمز خروج $($process.ExitCode)."} else {"Game launcher exited with code $($process.ExitCode)."}
  } catch {
    $Status.Text = if ($script:CurrentLanguage -eq 'ar') {"فشل التشغيل: $($_.Exception.Message)"} else {"Launch failed: $($_.Exception.Message)"}
    [System.Windows.MessageBox]::Show($Status.Text,'LARP Launcher','OK','Error') | Out-Null
  } finally { $window.Show(); $window.Activate() }
})
$window.ShowDialog() | Out-Null
