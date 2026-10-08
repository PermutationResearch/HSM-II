"""
Hermes Extension Server for HSM-II Integration

This FastAPI server extends [Hermes Agent](https://github.com/NousResearch/hermes-agent) with endpoints for HSM-II communication,
enabling the Rust-based HSM-II system to leverage Hermes's tool ecosystem.
"""

from __future__ import annotations

import asyncio
import logging
import os
from contextlib import asynccontextmanager
from datetime import datetime
from typing import Any, Dict, List, Optional
from uuid import uuid4

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import JSONResponse
from pathlib import Path
from security import authorized, write_skill
from fastapi.middleware.cors import CORSMiddleware
from pydantic import BaseModel, Field

# Configure logging
logging.basicConfig(level=logging.INFO)
logger = logging.getLogger(__name__)

# Try to import Hermes modules
# Note: This assumes Hermes is installed or in PYTHONPATH
try:
    from run_agent import AIAgent
    from tools.registry import registry
    HERMES_AVAILABLE = True
except ImportError:
    logger.warning("Hermes modules not available; execution is unavailable.")
    HERMES_AVAILABLE = False


# ============================================================================
# Pydantic Models
# ============================================================================

class ToolCall(BaseModel):
    name: str
    arguments: Dict[str, Any]
    result: Optional[Dict[str, Any]] = None


class Turn(BaseModel):
    turn_number: int
    role: str
    content: str
    tool_calls: Optional[List[ToolCall]] = None


class HSMIIContext(BaseModel):
    memory: Dict[str, str] = Field(default_factory=dict)
    user_profile: Dict[str, Any] = Field(default_factory=dict)
    hsmii_state: Dict[str, Any] = Field(default_factory=dict)


class ExecuteRequest(BaseModel):
    task_id: str = Field(default_factory=lambda: str(uuid4()))
    prompt: str
    toolsets: List[str] = Field(default_factory=lambda: ["web", "terminal"])
    max_turns: int = 20
    context: Optional[HSMIIContext] = None
    system_prompt: Optional[str] = None


class ExecuteResponse(BaseModel):
    task_id: str
    result: str
    tool_calls: List[ToolCall] = Field(default_factory=list)
    trajectory: List[Turn] = Field(default_factory=list)
    status: str  # "success", "partial_success", "failed", "timeout", "cancelled"
    metadata: Optional[Dict[str, Any]] = None


class HermesSkill(BaseModel):
    name: str
    description: str
    tags: List[str] = Field(default_factory=list)
    content: str
    source: Optional[str] = None
    metadata: Optional[Dict[str, Any]] = None


class SkillConflict(BaseModel):
    skill_name: str
    reason: str
    hermes_version: Optional[HermesSkill] = None
    hsmii_version: Optional[HermesSkill] = None


class SkillSyncResult(BaseModel):
    imported: List[HermesSkill] = Field(default_factory=list)
    exported: List[HermesSkill] = Field(default_factory=list)
    conflicts: List[SkillConflict] = Field(default_factory=list)


class HealthResponse(BaseModel):
    status: str
    version: str = "0.1.0"
    uptime_seconds: int
    available_toolsets: List[str]
    active_sessions: int


# ============================================================================
# Global State
# ============================================================================

class ServerState:
    def __init__(self):
        self.start_time = datetime.now()
        self.active_agents: Dict[str, AIAgent] = {}
        self.session_count = 0
        
    def get_uptime(self) -> int:
        return int((datetime.now() - self.start_time).total_seconds())

state = ServerState()


# ============================================================================
# FastAPI App
# ============================================================================

@asynccontextmanager
async def lifespan(app: FastAPI):
    """Application lifespan handler"""
    logger.info("Starting HSM-II Hermes Extension Server...")
    
    if HERMES_AVAILABLE:
        logger.info("Hermes modules loaded successfully")
        available = registry.get_available_toolsets()
        logger.info(f"Available toolsets: {available}")
    else:
        logger.warning("Hermes tools unavailable; execution fails closed")
    
    yield
    
    logger.info("Shutting down...")


app = FastAPI(
    title="HSM-II Hermes Extension",
    description="Bridge API between HSM-II and Hermes Agent",
    version="0.1.0",
    lifespan=lifespan
)

app.add_middleware(
    CORSMiddleware,
    allow_origins=[],
    allow_credentials=False,
    allow_methods=["*"],
    allow_headers=["*"],
)


@app.middleware("http")
async def authenticate(request: Request, call_next):
    token = os.getenv("HSM_HERMES_AUTH_TOKEN", "")
    if not token:
        return JSONResponse({"detail": "Hermes authentication is not configured"}, status_code=503)
    if not authorized(request.headers.get("authorization", ""), token):
        return JSONResponse({"detail": "invalid Hermes authorization"}, status_code=401)
    return await call_next(request)


# ============================================================================
# Routes
# ============================================================================

@app.get("/")
async def root():
    return {
        "service": "HSM-II Hermes Extension",
        "version": "0.1.0",
        "hermes_available": HERMES_AVAILABLE
    }


@app.get("/api/v1/health", response_model=HealthResponse)
async def health():
    """Health check endpoint"""
    available_toolsets = []
    
    if HERMES_AVAILABLE:
        available_toolsets = list(registry.get_available_toolsets().keys())
    
    return HealthResponse(
        status="healthy" if HERMES_AVAILABLE else "degraded",
        uptime_seconds=state.get_uptime(),
        available_toolsets=available_toolsets,
        active_sessions=len(state.active_agents)
    )


@app.get("/api/v1/toolsets")
async def get_toolsets():
    """Get available toolsets"""
    if HERMES_AVAILABLE:
        return list(registry.get_available_toolsets().keys())
    return []


@app.post("/api/v1/execute", response_model=ExecuteResponse)
async def execute(request: ExecuteRequest):
    """Execute a task via Hermes Agent"""
    logger.info(f"Executing task {request.task_id}")
    
    if not HERMES_AVAILABLE:
        raise HTTPException(status_code=503, detail="Hermes execution is unavailable")
    if request.system_prompt is not None or request.context is not None:
        raise HTTPException(status_code=422, detail="This adapter cannot yet honor custom system prompts or context")

    try:
        # Initialize agent
        agent = AIAgent(
            model=os.getenv("HERMES_MODEL", "anthropic/claude-opus-4"),
            enabled_toolsets=request.toolsets,
            max_turns=request.max_turns,
        )
        
        # Run blocking optional Hermes code outside the event loop.
        result = await asyncio.to_thread(agent.chat, request.prompt)

        # Extract trajectory/tool calls if available
        trajectory = []
        tool_calls = []
        
        if hasattr(agent, 'conversation_history'):
            for i, turn in enumerate(agent.conversation_history):
                trajectory.append(Turn(
                    turn_number=i + 1,
                    role=turn.get('role', 'unknown'),
                    content=turn.get('content', ''),
                ))
        
        # Determine status
        status = "partial_success"  # A chat response alone does not verify requested external work.
        
        return ExecuteResponse(
            task_id=request.task_id,
            result=result,
            tool_calls=tool_calls,
            trajectory=trajectory,
            status=status,
            metadata={
                "model": agent.model if hasattr(agent, 'model') else "unknown",
                "toolsets_used": request.toolsets,
                "completion_verified": False
            }
        )
        
    except Exception as e:
        logger.error(f"Execution failed: {e}")
        raise HTTPException(status_code=500, detail=str(e))


@app.post("/api/v1/skills/sync", response_model=SkillSyncResult)
async def sync_skills(skills: List[HermesSkill]):
    """Bidirectional skill synchronization"""
    logger.info(f"Syncing {len(skills)} skills from HSM-II")
    
    result = SkillSyncResult()
    
    # Import skills from HSM-II
    for skill in skills:
        try:
            # Save to Hermes skills directory
            write_skill(Path.home() / ".hermes" / "skills", skill.name, skill.content)
            
            result.imported.append(skill)
            logger.info(f"Imported skill: {skill.name}")
            
        except Exception as e:
            result.conflicts.append(SkillConflict(
                skill_name=skill.name,
                reason=f"Import failed: {str(e)}"
            ))
    
    # Export Hermes skills to HSM-II
    if HERMES_AVAILABLE:
        try:
            # Get Hermes skills
            hermes_skills_dir = os.path.expanduser("~/.hermes/skills")
            if os.path.exists(hermes_skills_dir):
                for filename in os.listdir(hermes_skills_dir):
                    if filename.endswith('.md') and not filename.startswith('hsmii_') and not Path(hermes_skills_dir, filename).is_symlink():
                        filepath = os.path.join(hermes_skills_dir, filename)
                        with open(filepath, 'r') as f:
                            content = f.read()
                        
                        skill = HermesSkill(
                            name=filename.replace('.md', ''),
                            description="Hermes skill",
                            content=content,
                            source="hermes"
                        )
                        result.exported.append(skill)
        except Exception as e:
            logger.error(f"Export failed: {e}")
    
    return result


@app.post("/api/v1/federation/message")
async def federation_message(message: dict):
    """Receive a federation message from HSM-II"""
    logger.info(f"Received federation message: {message.get('message_id')}")
    
    # Process stigmergic signal
    signal = message.get('signal', {})
    signal_type = signal.get('signal_type', 'unknown')
    
    # Route to appropriate gateway (Discord, Telegram, etc.)
    # This would integrate with Hermes's gateway system
    
    raise HTTPException(status_code=501, detail=f"Federation routing is unavailable for {signal_type}")


@app.get("/api/v1/agents/active")
async def get_active_agents():
    """Get list of active subagents"""
    return {
        "active_count": len(state.active_agents),
        "agents": [
            {"id": aid, "status": "running"}
            for aid in state.active_agents.keys()
        ]
    }


# ============================================================================
# Startup
# ============================================================================

if __name__ == "__main__":
    import uvicorn
    
    port = int(os.getenv("HERMES_EXTENSION_PORT", "8000"))
    host = os.getenv("HERMES_EXTENSION_HOST", "127.0.0.1")
    
    logger.info(f"Starting server on {host}:{port}")
    uvicorn.run(app, host=host, port=port)
