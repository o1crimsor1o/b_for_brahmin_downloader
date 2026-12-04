# Send a Fallout 76 mod pack to friends

If someone sent you **B for Brahmin Pack Installer**, start with [Install or update a pack](#install-or-update-a-pack). Use the desktop Downloader on Linux or Windows, or the Windows installer your publisher built for the pack. Open **Help with this pack** for the steps inside the installer, or run `brahmin-client pack-help` to read them in a terminal.

## Install or update a pack

1. Close Fallout 76 and open the desktop Downloader. On first launch, paste the Live Pack Setup from your publisher. If you received `brahmin-pack-installer.exe`, open it with that filename. It already has the live pack setup.
2. Pick your Steam or Xbox / Game Pass installation. If the installer can't find it, choose the folder that contains the Fallout 76 program. Check the suggested Fallout 76 Documents folder too.
3. Choose **Check Current Pack**. If the pack offers adult content, it appears under **Optional NSFW mods**. Optional mods are off until you select them. Check the pack again after changing selections.
4. You'll see the available version, the download size, and any files the update would remove. If a file you already have is in the way, the review shows where it is. Move that file somewhere safe if you want the pack's copy, then check again.
5. Choose **Install Current Pack** or **Update Pack**. If an update offers a new version of a settings file you've edited, choose **Keep My Edits** or **Replace and Back Up**.
6. Choose **Preview Config Changes** to review and save the Fallout 76 settings, or **Copy Ready-to-Paste Config** to do it yourself. Use **Check My Config** before starting the game.

When your friend publishes an update, reopen the same installer. Use **Undo Last Install** to reverse the last pack change, then review the game settings again.

## Test the pack installer on Linux

Run `make linux-pack-installer` and open `target/linux-gui/release/brahmin-pack-installer`. In Publisher, choose **Copy Live Pack Setup** and paste it into the Linux installer. It uses the same release checks, installer review, optional mods and config workflow as the Windows EXE. The first successful publish builds both platforms. Later updates reuse the installers. If a build fails, retry with **Build Both Installers** in Publisher.

## Make a pack on Linux

1. Open the **B for Brahmin Manager** Mods page and enable the mods you want to share.
2. Mark any adult-content mod as **NSFW**. Use **Pack Files** and **Dependency bundles** to check what each mod brings along. Files shared by several mods are included once.
3. If your pack includes xScal, put its `loadorder.txt` in the xScal bundle at the path xScal expects. The pack installer copies it as supplied. Include ReShade files only if you want them in the pack.
4. Choose **Make mod pack**. With Publisher set up, the review shows which files need uploading, which copies can be reused, and which files will leave the pack. Read the executable-file approvals before you publish.
   To continue with a saved draft, open **Publisher → Mod packs → Open Manager pack draft** and choose the draft JSON. Check the Drive folder and signing seed, then preview and publish. While Publisher works, the review shows the current stage, completed upload bytes and payload count, and the average upload speed for the last completed payload. Use **Abort publish** to stop before Publisher starts making the release live. Preview again to retry.
5. On Linux, open **Publisher → Mod packs → Manage published releases** to check what friends can install. Use **Restore earlier release** to make an earlier release available again. **Clear Live Production** stops new downloads. Cleanup has its own review and moves eligible files to Proton Drive Trash.

6. After the first publish, the Publisher report lists the Linux and Windows installer paths. Windows is signed when Authenticode is configured. You can also choose **Publisher → Mod packs → Copy Live Pack Setup** to share the setup for desktop Downloader users. They paste it once. Ordinary pack updates use the same setup.

The terminal Manager can also make a draft. On Mods, press **P** to save it, **N** to mark the selected mod as NSFW, or **D** to link or add a dependency. Open the desktop Manager for the full publishing review.

### Connect Manager to Publisher the first time

Sign in to Proton Drive on the Linux computer that will publish the pack. Create a separate folder in Proton Drive and share it with **Viewer** access. Copy the entire link, including the part after `#`. Use a pack folder with no separate Viewer password if you plan to make an EXE for friends.

For a brand-new pack, open **Mod packs → Pack settings** or a pack draft in Publisher and choose **Create signing seed**. Publisher creates the private file and fills in its path. For an existing pack, choose **Choose existing seed** and select the same seed you used to publish it. From the terminal, use `brahmin-admin pack-create-seed "$HOME/brahmin-pack.seed"` to create a seed.

Back up that file somewhere private. Start the Manager from a terminal that has these three settings. Fill in your own values and keep the Viewer link and seed file private.

| Setting | What to enter |
| --- | --- |
| `BRAHMIN_SHARE_URL` | The Viewer link you copied from Proton Drive |
| `BRAHMIN_PACK_DRIVE_ROOT` | The folder in your Proton Drive account, such as `/my-files/My Mod Pack` |
| `BRAHMIN_PACK_SIGNING_SEED` | The full path to the private pack signing seed file you set up with Publisher |

Here is what the Manager launch looks like after you replace the sample link and folder with your own.

```sh
export BRAHMIN_SHARE_URL='PASTE YOUR FULL VIEWER LINK HERE'
export BRAHMIN_PACK_DRIVE_ROOT='/my-files/My Mod Pack'
export BRAHMIN_PACK_SIGNING_SEED="$HOME/brahmin-pack.seed"
b-for-brahmin-gui
```

The Publisher desktop app uses its **Settings** screen for the Viewer link. Manager uses the settings above when it calls Publisher from inside **Make mod pack**. [Publisher setup](publisher.md#proton-drive-folders)

## Make the Windows EXE

Use **Publisher → Mod packs → Build the Windows installer**. Enter the folder where you downloaded the Downloader source files, make sure the pack ID and signing seed file match the pack, and confirm the Viewer link in Settings. Run **Build signed installer**, then choose **Open installer folder** when it finishes. A signing certificate and timestamp service are needed the first time you set this up. [Build and signing settings](../README.md#curated-mod-packs-and-shared-artwork)

The Publisher sign-in lets you update the pack on Proton Drive. The Viewer link lets friends download it. The private pack signing seed proves that a release came from you. The Windows signing certificate signs the installer program itself. Keep both private signing credentials on your machine.

## Back up your pack

In Publisher, open **Mod packs → Back up publishing keys and release history**. Enter an existing private backup folder and choose **Create private backup**. You can do this before the first publish, then again once you have release history.

Publisher saves a new copy each time. The backup contains your signing seed, any release history files that belong to that seed, and a settings file with the pack ID, Drive folder, and Viewer link. Keep this folder somewhere only you can read. Put a copy on an encrypted backup drive if you want it to survive a Linux disk failure.

To save a fresh recovery copy automatically whenever you publish, roll back, retire, or change which releases are retained, set `BRAHMIN_PACK_BACKUP_DIR` to an existing private folder before starting Manager or Publisher. If the backup fails, Publisher reports it separately from the release result.

When restoring, copy the files in the backup's `signing` folder back together with their original filenames. Use `pack-settings.json` to look up the pack ID, folder, and Viewer link.

## If a link or signing credential is lost

- **Proton account access.** Recover access to the same account and folder first. Existing installers can keep using the same Viewer link if it remains active.
- **Viewer link.** If Proton issues a different link for the existing folder, build a new EXE with the new link and the same pack ID and signing seed. Keep the release history and the current publication in place. Send the new EXE to your players.
- **Pack signing seed.** Restore the exact original file from a private backup. Keep the matching release journal beside it so rollback and cleanup retain their history. If the seed is permanently lost, existing EXEs can't accept releases signed with a new seed. Start a new pack and share with a new EXE. Treat it as a fresh install. On Windows, rename the old `Pack Installer` folder under `%LOCALAPPDATA%\B for Brahmin` to `Pack Installer (old pack)` so the new pack gets its own release history. Use a clean Fallout 76 folder for the new pack or restore the old game's files before switching. Keep the old records and backups until the migration is complete.
- **Windows signing certificate.** Renew or replace the certificate when building the next EXE. Keep the pack signing seed and Viewer link if they still work. They are what the installer uses to verify pack updates.
