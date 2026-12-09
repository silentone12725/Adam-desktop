# Installing the Adam MSIX on Windows

The MSIX package (`adam-<version>.msix`) is signed with a self-issued certificate, **Silent One** (`CN=Silent One`). Windows
only installs a sideloaded package whose certificate it trusts, so you install the public certificate first
(`Silent-One-Code-Signing.cer`, attached to the same release). Nothing here installs a private key: the `.cer` holds only
the public half, which lets Windows check the package's signature.

Requires Windows 10 version 2004 (build 19041) or later, 64-bit.

## 1. Check the certificate

Do this before you trust it. The SHA-256 fingerprint of `Silent-One-Code-Signing.cer` must be:

```
B1:6B:83:AE:4E:21:38:C2:72:4D:EE:7F:6C:77:39:56:89:DF:5F:DF:0E:4A:36:F9:86:FC:05:3F:62:56:29:29
```

In PowerShell, from the folder you downloaded it to:

```powershell
(Get-PfxCertificate .\Silent-One-Code-Signing.cer).GetCertHashString('SHA256')
```

The result, without the colons, must read `B16B83AE4E2138C2724DEE7F6C77395689DF5FDF0E4A36F986FC053F62562929`. If it does not,
stop: do not install the certificate or the package.

## 2. Trust the certificate for packages

Open **PowerShell as Administrator** (right-click Start, "Terminal (Admin)") and run:

```powershell
Import-Certificate -FilePath .\Silent-One-Code-Signing.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople
```

This puts it in **Trusted People**, the store Windows consults for sideloaded packages. It does not make Windows trust the
certificate for websites or for programs outside packages.

Without PowerShell: double-click the `.cer`, choose **Install Certificate**, pick **Local Machine**, then **Place all
certificates in the following store** and browse to **Trusted People**, and finish the wizard.

## 3. Install the package

Double-click `adam-<version>.msix` and press **Install**, or in PowerShell:

```powershell
Add-AppxPackage .\adam-<version>.msix
```

If Windows says the package is not trusted or the publisher cannot be verified, step 2 did not take effect (it needs
Administrator rights and the Local Machine store).

Adam's settings, Apple Music sign-in and caches stay in `%APPDATA%\adam` and `%LOCALAPPDATA%\adam` when you remove the
package. Settings → Your data → Delete all Adam data removes them.

## 4. Update, remove

* **Update:** install the newer `.msix` the same way; it replaces the old package.
* **Remove Adam:** Settings → Apps → Installed apps → Adam → Uninstall.
* **Remove the certificate** (once you no longer want to install packages signed by it):

  ```powershell
  Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Subject -eq 'CN=Silent One' | Remove-Item
  ```

## What trusting this certificate means

Anyone who holds the matching private key can sign packages that your PC will then install without a warning. Only the
project owner holds it. If you would rather not trust it, use the regular installer (`adam-setup-<version>.exe`) instead:
Windows then shows "Windows protected your PC" (More info → Run anyway) because that installer is not signed with a
certificate Windows already trusts.

The MSIX is not for the Microsoft Store: Adam downloads Apple's FairPlay libraries on first launch for lossless playback.
