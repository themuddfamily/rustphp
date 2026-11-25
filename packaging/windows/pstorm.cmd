@echo off
rem pstorm: reference-ide's command-line launcher name. Runs rustphp.exe from this folder
rem with the same arguments (pstorm . / pstorm --line 12 src\index.php / pstorm diff a b).
"%~dp0rustphp.exe" %*
