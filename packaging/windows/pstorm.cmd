@echo off
rem pstorm: the common PHP-IDE command-line launcher name. Runs rustphp.exe from this folder
rem with the same arguments (pstorm . / pstorm --line 12 src\index.php / pstorm diff a b).
"%~dp0rustphp.exe" %*
