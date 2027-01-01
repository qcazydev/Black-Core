; Reserve both directories exclusively. An earlier installer may have left
; files needed for recovery in either one. Never adopt or clean those paths.
; On failure return the Win32 error in $1 and the failing path in $2.
Function ReserveWorkFolders
  StrCpy $3 0
  StrCpy $4 ""
candidate:
  StrCpy $stage "$INSTDIR\.bc-stage$4"
  StrCpy $backup "$INSTDIR\.bc-backup$4"
  StrCpy $2 "$stage"
  System::Call 'kernel32::CreateDirectoryW(w "$stage",p0)i.r0 ?e'
  Pop $1
  StrCmp $0 0 collision

  StrCpy $2 "$backup"
  System::Call 'kernel32::CreateDirectoryW(w "$backup",p0)i.r0 ?e'
  Pop $1
  StrCmp $0 0 release_stage
  ClearErrors
  Return
release_stage:
  ; Only this run's empty staging directory belongs to us.
  RMDir "$stage"
collision:
  StrCmp $1 183 next_candidate
  StrCmp $1 80 next_candidate failed
next_candidate:
  IntOp $3 $3 + 1
  StrCpy $4 "-$3"
  IntCmp $3 64 failed candidate failed
failed:
  StrCpy $stage ""
  StrCpy $backup ""
  SetErrors
FunctionEnd
