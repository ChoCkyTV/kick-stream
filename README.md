# Play Stream

Antes se chamava Kick Stream.

Um programa leve para Windows, feito em Rust, só para assistir às lives da [Kick](https://kick.com) e da [Twitch](https://www.twitch.tv).

- Seus canais seguidos do lado, com quem está ao vivo primeiro: Kick em cima, em verde, e Twitch embaixo, em roxo
- As duas contas conectadas ao mesmo tempo, cada uma com a sua foto
- Live com o chat do lado, modo teatro e tela cheia
- Chat para ler e escrever, com emotes, respostas e envio de emote com um clique
- Configurações de chat como no site: distintivos, cor do nome, aparência, usuários mutados e chat em janela separada
- Microfone que digita o que você fala, tudo no seu PC
- Voltar a live para ver o que já passou
- Várias lives em abas
- Atualiza sozinho com um clique quando sai versão nova

## Baixar

Pegue o `KickStream-Setup.exe` em [Releases](../../releases/latest), abra e siga o instalador. Precisa de Windows 10 ou 11 de 64 bits.

O Windows pode avisar que não reconhece o programa, porque ele não tem assinatura digital paga. Clique em **Mais informações** e depois em **Executar assim mesmo**.

O login é feito na página da própria Kick ou da própria Twitch, e o app não vê a sua senha. A sessão fica criptografada no seu PC. Os atalhos estão no [LEIA-ME.txt](LEIA-ME.txt).

## Gerar o instalador

O GitHub faz tudo: mude `version` no `Cargo.toml`, escreva as novidades no `NOTAS.md` e vá em **Actions > Gerar o instalador > Run workflow**. O instalador aparece em Releases.

Para compilar no seu PC, instale o [rustup](https://rustup.rs) com `stable-x86_64-pc-windows-gnu` e o 7-Zip, e rode:

```powershell
.\baixar-pecas.ps1
.\build.ps1
```

## Créditos

Não é um app oficial da Kick nem da Twitch. As lives da Twitch tocam no player oficial dela, com os anúncios dela.

- Vídeo: [libmpv](https://mpv.io), sob GPL/LGPL, [versão 20261210](https://github.com/shinchiro/mpv-winbuild-cmake/releases/tag/20261210) compilada por shinchiro/mpv-winbuild-cmake
- Voz: [whisper.cpp](https://github.com/ggml-org/whisper.cpp), sob MIT
- Fonte: [Inter](https://rsms.me/inter), sob OFL
