Name:           b-for-brahmin-downloader
Version:        0.31.0
Release:        1%{?dist}
Summary:        Download and share Fallout 76 mods and mod packs
License:        MIT
URL:            https://github.com/o1crimsor1o/b_for_brahmin_downloader
Source0:        %{name}-%{version}.tar.gz
ExclusiveArch:  x86_64

BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  pkgconf-pkg-config
Requires:       hicolor-icon-theme
Requires:       libglvnd-egl
Requires:       libglvnd-glx
Requires:       libxkbcommon
Recommends:     libwayland-client
Recommends:     libwayland-cursor
Recommends:     libwayland-egl
Recommends:     libX11
Recommends:     libXcursor
Recommends:     libXi
Recommends:     libxkbcommon-x11
Recommends:     libXrandr

# The release builds carry no debug information to split out.
%global debug_package %{nil}

%description
B for Brahmin Downloader installs mods and mod packs that a friend shared
through a Proton Drive Viewer link, checking every file before it replaces
anything. B for Brahmin Publisher, for the person sharing, publishes mods and
packs and needs the proton-drive command-line tool. Both come as a desktop
and a terminal program.

%prep
%autosetup

%build
%make_build linux CARGO_ARGS=--frozen

%install
make install DESTDIR="%{buildroot}" PREFIX=%{_prefix} BINDIR=%{_bindir} DATADIR=%{_datadir} MANDIR=%{_mandir} CARGO_ARGS=--frozen

%check
cargo test --workspace --frozen

%files
%license LICENSE
%doc README.md
%{_bindir}/brahmin-admin-gui
%{_bindir}/brahmin-admin-tui
%{_bindir}/brahmin-client-gui
%{_bindir}/brahmin-client-tui
%{_datadir}/applications/brahmin-admin-gui.desktop
%{_datadir}/applications/brahmin-client-gui.desktop
%{_datadir}/icons/hicolor/*/apps/brahmin-admin-gui.png
%{_datadir}/icons/hicolor/*/apps/brahmin-client-gui.png
%{_mandir}/man1/brahmin-admin*.1*
%{_mandir}/man1/brahmin-client*.1*

%changelog
* Thu Dec 03 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.31.0-1
- Package the Downloader and Publisher with desktop entries and icons.
