$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -cne 'Desktop' -or
    $PSVersionTable.PSVersion.Major -ne 5 -or $PSVersionTable.PSVersion.Minor -ne 1) { exit 91 }
$self = [System.Diagnostics.Process]::GetCurrentProcess()
try {
  if ($self.Id -ne $PID) { exit 92 }
  $started = ([DateTimeOffset]($self.StartTime)).ToUnixTimeMilliseconds()
  $culture = [System.Globalization.CultureInfo]::InvariantCulture
  [Console]::WriteLine('COMGU-ARM-PS51 ' + $PID.ToString($culture) + ' ' + $started.ToString($culture))
} finally { $self.Dispose() }
