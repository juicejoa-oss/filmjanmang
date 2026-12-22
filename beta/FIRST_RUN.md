# 필름잔망 / FilmJanMang 0.5.0 — 첫 실행 안내

폴더째 맡기면 에이전트가 편집하고, 사람은 고칠 구간을 찍어
지시하는 영상 편집 프로그램입니다. 아직 완성품은 아니니, 막히는
지점을 알려주시면 다음 버전에 반영합니다.

## 시작하기

1. FilmJanMang을 실행합니다. (설치 시 바탕화면/시작 메뉴 바로가기 생성)
2. 영상을 열고 오른쪽 ClickChat 패널을 엽니다. 브리지는 자동으로
   시작됩니다. 패널 위쪽에 초록 점이 보이면 됩니다. Python을 따로
   설치할 필요가 없습니다. 패널은 처음에 영어로 열립니다. 패널 언어를 바꾸려면 패널 위쪽의
   "ClickChat 언어"에서 고르세요. 메뉴 언어와 따로 정할 수 있습니다.
   "다른 브리지가 포트를 쓰고 있어요"가 보이면 구버전 브리지
   프로그램이 떠 있는 것이니, 그것을 종료한 뒤 실행 버튼 아래
   "더보기"의 "브리지 다시 시작"을 누르세요. 에이전트 연결이
   엉켜 다른 에이전트가 못 붙으면 "더보기"의 "에이전트 연결
   끊기"로 해제하거나 "브리지 다시 시작"을 누르세요.
3. 오른쪽 ClickChat 패널 위쪽, 언어 선택 바로 아래에 "아직 AI
   에이전트가 이 창을 사용할 수 없어요"라는 노란 문구가 보이면,
   그 옆의 작은 "AI 에이전트 허용 설정 열기" 버튼을 눌러 설정에서
   허용을 직접 켜세요. ("더보기" 안에 있는 게 아닙니다.) 이 허용은
   사용자가 직접 켜야 하며, 에이전트가 대신 켤 수 없습니다. 이
   문구가 안 보이면 이미 허용된 상태입니다.
4. 에이전트에게 연결을 시킵니다. 연결은 각 에이전트의 채팅에서
   합니다. 프로그램은 연결된 에이전트를 표시만 합니다.

## 에이전트 연결 — 페어링 코드

ClickChat 패널 위쪽 "에이전트 연결"에 6자리 페어링 코드가
보입니다. 처음 연결할 때는 그 위의 "에이전트에게 줄 연결 명령
복사" 버튼을 한 번 누르고, 복사된 문장을 에이전트 채팅에
붙여넣으세요. 스킬 파일 위치, 페어링 코드, 연결 절차가 한 번에
들어 있습니다. 에이전트가 한 번 페어링하면 이후에는 발급된
토큰으로 바로 연결됩니다. 코드는 페어링할 때마다 바뀝니다.

### Muse (클라우드 에이전트)
Muse는 사용자 PC 안에 있지 않으므로, 먼저 패널에서 "다른
기기의 에이전트 허용"을 켜세요. 이 컴퓨터에 닿을 수 있는 누구나
페어링을 시도할 수 있으니, Tailscale 같은 신뢰하는 개인
네트워크에서만 켜세요. 그다음 Muse 채팅에 이렇게 말하세요.

> 필름잔망에 페어링해줘. 페어링 코드는 123456이고, 내 PC의
> Tailscale 주소는 100.x.x.x야. 동봉된 AGENT_SKILL.md 절차를
> 따라줘.

SSH로 PC에 들어갈 필요는 없습니다. Tailscale이 켜져 있어 Muse가
PC 주소에 닿을 수 있으면 됩니다. 처음 연결할 때 Windows 방화벽
허용 창이 뜨면 허용하세요.

동봉된 `AGENT_SKILL.md`를 Muse에게 주면 페어링 절차와 대표 연산
예시(푸시인, 침묵 컷, 자막 등 실제 명령)를 그대로 따릅니다.

### 스킬 파일 두 개 (기본 + 개인화)
설치 폴더에는 스킬 파일이 두 개 들어 있습니다.

- `AGENT_SKILL.md` — 기본 스킬. 업데이트 때마다 새 버전으로
  교체되니 고치지 마세요. 고쳐도 다음 업데이트에서 사라집니다.
- `AGENT_SKILL_PERSONAL.md` — 내 개인화 파일. 업데이트가
  덮어쓰지 않습니다. 내 편집 스타일(자막 위치, 푸시인 정도,
  폴더 규칙 등)은 여기에 적거나, 에이전트에게 "이 스타일
  기억해줘"라고 말하면 에이전트가 여기에 쌓아 둡니다.

에이전트는 기본 스킬을 먼저 읽고 개인화 파일을 나중에 읽어,
스타일이 다르면 개인화 쪽을 따릅니다.

개인화 파일은 필름잔망을 쓸 때만 유효한 내 편집 스킬입니다.
업데이트가 덮어쓰지 않고, 프로그램을 제거해도 설치 폴더에
남습니다. 다시 설치하면 그대로 이어서 쓸 수 있습니다.
오래 쌓인 개인화는 잃지 않도록 따로 복사해 관리하세요.
완전히 지우려면 제거 후 `AGENT_SKILL_PERSONAL.md` 파일을
직접 삭제하면 됩니다.

### 같은 PC의 로컬 에이전트 (Claude Code, Codex 등)
PC 안에서 도는 에이전트는 `http://127.0.0.1:8189` 로 바로 접근합니다.
에이전트 채팅에 패널의 페어링 코드와 `AGENT_SKILL.md` 내용을 주고
페어링과 큐 확인을 시키세요. "다른 기기의 에이전트 허용"은 켜지
않아도 됩니다.

### 에이전트 이름 주의
한국어 이름은 HTTP 헤더에 넣을 수 없습니다. 이름은 요청 본문의
`agent_name` 필드로 보내야 합니다. (AGENT_SKILL.md에 적혀 있습니다.)

## 기본 사용법

ClickChat 패널은 구간/클립 지목이 필요한 지시 전용입니다. 구간
지정 없이 말로 설명할 수 있는 일반 지시는 패널을 거치지 말고
에이전트 채팅에서 말로 지시하면 됩니다.

1. 타임라인에서 고칠 구간을 I/O 키로 지목하거나 클립을 선택합니다.
   (마커와는 다릅니다. 구간이 없으면 패널이 경고합니다.)
2. ClickChat 패널에 지시를 쓰고 "실행"을 누르면 큐에 들어갑니다.
3. 에이전트 채팅에 알려서 작업을 가져가게 합니다. (상시 감시는 하지
   않습니다. 알려줘야 가져갑니다.)
4. 결과가 돌아오면 검수 단계 없이 타임라인에 바로 적용되고
   "작업완료"로 표시됩니다. 재생해서 확인하고, 마음에 안 드는
   부분만 다시 지목해 원복/수정을 지시하세요. 되돌리기는
   Ctrl+Z로도 됩니다. 편집이 안 된 결과는 "실패"로 짧게
   표시됩니다.
5. 폴더 작업은 패널이 아니라 에이전트 채팅으로 맡깁니다. 예를 들어
   "이 폴더 영상들 자막 넣고 침묵 잘라줘. 원본은 덮어쓰지 말고
   결과 폴더에 저장해줘"처럼 말하면 됩니다. 구간 지목이 필요 없는
   지시는 전부 채팅으로 하는 것이 원칙입니다.

## 카메라 프리셋

타임라인에서 원하는 프레임을 놓고 상단 Help 오른쪽의
"Camera presets" 버튼을 누르세요. 비교 창에서 원본과 추천
룩, 다른 룩을 한 번에 보고 강도를 조절한 뒤, 적용할 구간
(I/O)을 찍고 고른 룩을 그 구간에만 적용합니다. 실제 처리는
연결된 에이전트가 합니다.

## 뮤즈 영상수정

구간(I/O)을 찍거나 클립을 선택한 뒤 상단 "Camera presets" 옆의
"뮤즈 영상수정" 버튼을 누르세요. 인물교체·배경교체·부분수정·
잘못된 동작 수정(FLF 재생성) 중 하나를 고르고 지시와
참조이미지를 넣으면 작업이 큐에 들어갑니다. FLF는 앞 클립의
끝 프레임을 첫 이미지로, 뒤 클립의 첫 프레임을 끝 이미지로
써서 구간을 재생성합니다. 실제 생성은 연결된 에이전트가 합니다.

## 피드백 보낼 때

ClickChat 패널 실행 버튼 아래 "더보기" 안의 "진단 정보 복사" 버튼을 눌러 피드백 폼에
붙여넣어 주세요. 버전·환경 정보와 함께 개인화 스킬 파일
(`AGENT_SKILL_PERSONAL.md`) 내용이 포함되며, 복사 전에 포함
여부를 묻는 안내창이 뜹니다. 확인을 눌러야 복사되고, 피드백
폼에 붙여넣으면 개발자에게 전달됩니다. 파일 경로나 토큰은
들어가지 않습니다.

스킬 문서를 고친 부분이 있으면 피드백 폼의 "스킬 문서에서 고친
부분" 칸에 적어 주세요. 직접 적기 어려우면 에이전트에게 이렇게
말하면 됩니다.

> 필름잔망 스킬 문서에서 내가 고친 부분(개인화 파일에 추가한
> 내용 포함)을 정리해서 피드백 폼에 붙여넣을 수 있게 해줘.

공통으로 나오는 수정은 골라서 다음 기본 스킬에 반영합니다.
개인 취향에 맞는 수정은 개인화 파일에 그대로 두시면 됩니다.

## 알려진 제한 사항

- Windows 전용입니다.
- 원본 영상 파일은 백업해 두고 테스트하세요.
- 설치 파일에 코드 서명이 없어 처음 실행할 때 Windows SmartScreen
  경고("Windows의 PC 보호")가 뜰 수 있습니다. "추가 정보 → 실행"을
  눌러야 설치가 진행됩니다.
- Muse 웹 페이지는 Microsoft Edge WebView2 런타임이 필요합니다.
  Windows 11은 기본 포함, Windows 10은 없을 수 있습니다. 없으면
  설치 중 안내가 뜹니다.
- 에이전트가 없으면 큐 작업은 처리되지 않습니다. 편집기 자체는
  일반 편집기로 쓸 수 있습니다.

## 제거

Windows 설정 → 앱 → FilmJanMang 제거. 큐 데이터는
`%LOCALAPPDATA%\FilmJanMang\bridge` 에 남고, 개인화 스킬
`AGENT_SKILL_PERSONAL.md`도 설치 폴더에 남습니다(재설치 시
이어서 사용). 완전히 지우려면 그 폴더와 개인화 파일도
삭제하세요.

---

# FilmJanMang 0.5.0 — First run (English summary)

FilmJanMang is a video editor where your own AI agent does the edit
and you point at the exact range to fix. Windows only.
Back up originals. The panel starts in English; change it with the
language selector at the top of the panel.

1. Launch FilmJanMang, open a video, open the ClickChat panel. The
   bridge starts automatically; no Python install is needed.
2. If the panel says agents are not allowed yet, press "Open AI
   Integrations settings" and turn the allowance on yourself; an
   agent cannot turn it on for you.
3. Pair your agent with the 6-digit code shown under "Agent
   connection" in the ClickChat panel. For the first connection,
   press "Copy connection instructions for your agent" there once
   and paste the copied message into your agent's chat; it carries
   the skill file locations, the pairing code, and the connection
   steps together. The agent pairs once and keeps the issued token
   secret. The code changes after every pairing.
   - Muse (cloud / another device): turn on "Allow agents on
     other devices" in the panel first, and tell Muse the code
     plus this PC's Tailscale address. No SSH into the PC is
     needed; a trusted private network such as Tailscale is the
     route. Allow the Windows Firewall prompt if it appears.
   - Local agents on the same PC: direct localhost access
     (`127.0.0.1:8189`); the other-devices allowance can stay off.
4. The panel is for instructions that need pointing. Anything you
   can explain in words, just tell your agent in chat. Otherwise
   point at a range (I/O keys) or select a clip, write an instruction,
   press Execute, then tell your agent. Results come back as "Done"
   and applies to the timeline immediately (no review step),
   shown as "Done". Play
   it back; point at anything you dislike and ask for a revert or
   fix. Ctrl+Z also undoes. A result that edited nothing shows
   "Failed".
   Folder work is asked for in agent chat, not in the panel: tell
   your agent which folder and what to do, and that originals must
   not be overwritten.
5. Feedback: press "Copy diagnostics" (under "More" in the panel) and
   paste it into the feedback form. It includes your personal skill
   file (AGENT_SKILL_PERSONAL.md); a consent dialog asks before
   copying, and pasting it into the form sends it to the developer.
   No file paths or tokens.
   Two skill files ship in the install folder: `AGENT_SKILL.md`
   (base skill, replaced on every update — do not edit it) and
   `AGENT_SKILL_PERSONAL.md` (your personal file, never
   overwritten). Put your editing style in the personal file, or
   tell your agent to remember it there. The personal file is only
   for FilmJanMang, stays in the install folder after uninstall
   (so a reinstall picks it up again), and is worth backing up
   separately once it grows; delete the file itself to remove it
   completely. If you changed anything
   in the skill docs, note it in the feedback form's skill-changes
   field, or ask your agent: "Summarize what I changed in the
   FilmJanMang skill docs, including my personal file, so I can
   paste it into the feedback form."
6. The installer is unsigned, so SmartScreen may warn
   ("More info → Run anyway"). The Muse web page needs the Edge
   WebView2 runtime (built into Windows 11).
7. Camera presets: put the playhead on the frame you want, then
   press "Camera presets" at the top, to the right of Help.
   Compare the original, suggested looks, and other looks in one
   window, adjust Strength, point at a range (I/O), and apply the
   chosen look to that range only. Your agent does the processing.
8. Muse video edit: point at a range (I/O) or select a clip, then
   press "뮤즈 영상수정" beside Camera presets. Choose person,
   background, or partial replacement, or FLF regeneration for
   wrong motion; add an instruction and an optional reference
   image, and the job is queued for your agent. FLF uses the
   previous clip's last frame as the first image and the next
   clip's first frame as the last image.
9. Mini window: it appears only when you turn mini mode on, or when
   your agent starts work by chat while the app was not running
   (the agent launches it with `--clickchat-mini`). A running full
   window never shrinks on its own when a job starts.
